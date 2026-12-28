//! Whether a source can be read or written, and who waits for that.
//!
//! Nothing here knows the kernel, a task or a waker. `W` is what somebody leaves behind who
//! waits. The word of each side says what the edges of the kernel reported, and a table under
//! one lock holds the waiters of both sides.
//!
//! **Order.** Waiters of a side are woken in the order in which they began to wait, one for each
//! edge. Whoever was woken and is done, or gives up, wakes the next one while the side is still
//! ready. Whoever finds nothing keeps its place. An operation that finds the side ready runs at
//! once, so it can overtake those that wait. At the end of a stream all are woken.
//!
//! **No waiter is lost.** While a side is ready and somebody sleeps, either an edge has yet to
//! take one of them, or one that was taken has yet to call [`Readiness::leave`] or to clear the
//! side. That does not hold for a future that was woken and is kept without being polled or
//! dropped.
//!
//! WAITING is set exactly while the table has a waiter of that side, whenever the lock is free.
//! So an edge that wakes nobody and an operation that never waited take no lock.
use crate::sys::sync::{
    atomic::{AtomicU32, Ordering::SeqCst},
    Mutex, MutexGuard,
};

mod waiters;
pub use waiters::Woken;
use waiters::{Number, Table};

/// Which half of a source an operation uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Reading and accepting.
    Read,
    /// Writing and connecting.
    Write,
}

const READY: u32 = 1;
const CLOSED: u32 = 2;
const URGENT: u32 = 4;
const WAITING: u32 = 8;
/// The kernel refused to watch the source.
const BROKEN: u32 = 16;
/// Edges are counted in the rest of the word.
const EDGE: u32 = 32;

/// What an edge says besides that the side is ready.
#[derive(Clone, Copy, Default)]
pub struct Signs {
    /// The stream had ended.
    pub closed: bool,
    /// Urgent data can cut a read short.
    pub urgent: bool,
    /// There will be no further edge, because the source is not watched.
    pub broken: bool,
}

/// The word as an operation saw it before it began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen(u32);

impl Seen {
    /// Whether a short transfer means that nothing is left. Not after the end, which came in
    /// the same edge, and not with urgent data.
    pub fn trusts_short(self) -> bool {
        self.0 & (CLOSED | URGENT) == 0
    }
    /// Whether nobody watches the source.
    pub fn is_broken(self) -> bool {
        self.0 & BROKEN != 0
    }
}

// The decisions about a word.

fn is_ready(word: u32) -> bool {
    word & READY != 0
}

fn has_waiters(word: u32) -> bool {
    word & WAITING != 0
}

fn after_edge(word: u32, signs: Signs) -> u32 {
    let closed = if signs.closed { CLOSED } else { 0 };
    let urgent = if signs.urgent { URGENT } else { 0 };
    let broken = if signs.broken { BROKEN } else { 0 };
    word.wrapping_add(EDGE) | READY | closed | urgent | broken
}

/// None if an edge came after `seen`. A waiter that came or went does not matter.
fn after_nothing_left(word: u32, seen: Seen) -> Option<u32> {
    (word / EDGE == seen.0 / EDGE).then_some(word & !READY)
}

/// None if nobody has to wait.
fn with_waiter(word: u32) -> Option<u32> {
    (!is_ready(word)).then_some(word | WAITING)
}

fn without_waiters(word: u32) -> u32 {
    word & !WAITING
}

/// The place of an operation in the row of its side. [`Readiness::leave`] is its only end: an
/// operation that was woken has to wake the next one if it leaves the side ready.
#[must_use = "the next one may wait for it"]
#[derive(Debug)]
pub struct Ticket {
    side: Side,
    number: Number,
}

/// Both sides of one source.
pub struct Readiness<W> {
    words: [AtomicU32; 2],
    table: Mutex<Table<W>>,
}

impl<W> Default for Readiness<W> {
    /// Nothing is ready.
    fn default() -> Self {
        Self {
            words: [AtomicU32::new(0), AtomicU32::new(0)],
            table: Mutex::default(),
        }
    }
}

impl<W> Readiness<W> {
    fn word(&self, side: Side) -> &AtomicU32 {
        &self.words[side as usize]
    }

    fn lock(&self) -> MutexGuard<'_, Table<W>> {
        // No code of a user runs under this lock, so it is never poisoned.
        self.table.lock().unwrap()
    }

    /// Whether the kernel refused to watch the source.
    pub fn is_broken(&self) -> bool {
        Seen(self.read(Side::Read)).is_broken()
    }

    // One atomic operation each.

    fn read(&self, side: Side) -> u32 {
        self.word(side).load(SeqCst)
    }

    /// Returns the word before.
    fn change(&self, side: Side, new: impl Fn(u32) -> Option<u32>) -> Result<u32, u32> {
        let mut seen = self.read(side);
        loop {
            let Some(next) = new(seen) else {
                return Err(seen);
            };
            match self.word(side).compare_exchange(seen, next, SeqCst, SeqCst) {
                Ok(_) => return Ok(seen),
                Err(now) => seen = now,
            }
        }
    }

    /// With the lock, after a waiter has gone.
    fn settle(&self, side: Side, table: &MutexGuard<'_, Table<W>>) {
        if table.is_empty(side) {
            let _ = self.change(side, |word| Some(without_waiters(word)));
        }
    }

    /// The kernel reported something. Change the word, then take the waiters under the lock.
    pub fn edge(&self, side: Side, signs: Signs) -> Woken<W> {
        let before = self.change(side, |word| Some(after_edge(word, signs)));
        if !before.is_ok_and(has_waiters) {
            return Woken::Nobody;
        }
        let mut table = self.lock();
        let woken = if signs.closed || signs.broken {
            table.take_all(side)
        } else {
            table.take_first(side).map_or(Woken::Nobody, Woken::One)
        };
        self.settle(side, &table);
        woken
    }

    /// Whether an operation may run. **One that runs without a ticket owes nothing at its end,
    /// also if others sleep:** then an edge or one that was woken still has to look after
    /// them.
    pub fn may_try(&self, side: Side) -> Option<Seen> {
        let word = self.read(side);
        is_ready(word).then_some(Seen(word))
    }

    /// An operation that would block, or a short transfer, has shown that nothing is left. An
    /// edge that came after `seen` is kept.
    pub fn nothing_left(&self, side: Side, seen: Seen) {
        let _ = self.change(side, |word| after_nothing_left(word, seen));
    }

    /// Wait as the only operation of a side, without a ticket. Returns whether it has to. The
    /// value that `waiter` replaces is dropped without the lock.
    #[must_use = "if not, it has to try again"]
    pub fn wait_alone(&self, side: Side, waiter: impl FnOnce() -> W) -> bool {
        self.wait_in(side, |table| table.put_alone(side, waiter()))
            .is_some()
    }

    /// Wait as one of several, at the end of the row or at the old place. Refused if the side is
    /// ready. Then the old ticket stays as it is.
    #[must_use = "if not, it has to try again"]
    pub fn wait(
        &self,
        side: Side,
        ticket: &mut Option<Ticket>,
        waiter: impl FnOnce() -> W,
    ) -> bool {
        let old = self.wait_in(side, |table| {
            let number = ticket.as_ref().map(|ticket| ticket.number);
            let (number, old) = table.put(side, number, waiter());
            *ticket = Some(Ticket { side, number });
            old
        });
        old.is_some()
    }

    /// An edge changes the word before it looks for waiters under this lock. So either it finds
    /// the new one, or the exchange here finds the side ready.
    fn wait_in(
        &self,
        side: Side,
        put: impl FnOnce(&mut Table<W>) -> Option<W>,
    ) -> Option<Option<W>> {
        let mut table = self.lock();
        self.change(side, with_waiter).ok()?;
        Some(put(&mut table))
    }

    /// The end of an operation that waited, with any result or without one. If it was woken and
    /// leaves the side ready, this returns the next one, which the caller wakes.
    #[must_use = "nobody else wakes it"]
    pub fn leave(&self, ticket: Ticket) -> Option<W> {
        let Ticket { side, number } = ticket;
        if !has_waiters(self.read(side)) {
            // Nobody is in the row, so this one was taken and there is no next one.
            return None;
        }
        let mut table = self.lock();
        let own = table.remove(side, number);
        // If it was still there, somebody else owes the wake, or an edge is on its way.
        let next = match own {
            None if is_ready(self.read(side)) => table.take_first(side),
            _ => None,
        };
        self.settle(side, &table);
        drop(table);
        // Code of a user.
        drop(own);
        next
    }
}
