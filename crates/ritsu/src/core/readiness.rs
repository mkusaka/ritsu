//! Whether a source can be read or written, and who waits for that.
//!
//! Nothing here knows the kernel, a task or a waker. `W` is what somebody leaves behind who
//! waits. The word of each side says what the edges of the kernel reported, and a table under
//! one lock holds the waiters of both sides.
//!
//! **An edge wakes all that wait on its side**, in the order in which they began. Whoever comes
//! first takes what is there, and the others wait for the next edge. So there is no order of
//! service, and an operation that finds the side ready runs at once.
//!
//! Waking only one would save wakes if several receive from one socket. But one that is woken and
//! only kept, in a busy task or behind a branch of a `select!`, would then keep the data from the
//! others without a bound.
//!
//! **No waiter is lost.** Whenever the lock is free, a side with a waiter is not ready, unless an
//! edge has changed the word and has yet to take the lock. So each waiter gets the next edge.
//!
//! WAITING is set exactly while the table has a waiter of that side, whenever the lock is free.
//! So an edge that wakes nobody and an operation that never waited take no lock.
//!
//! `proofs/readiness.rs` proves both for any number of threads. It reads this file as it is
//! compiled. So a function that takes the lock ends it with `unlock`, on each way out.
use crate::moving_core::sys::sync::{
    atomic::{AtomicU32, Ordering::SeqCst},
    Mutex, MutexGuard,
};

#[cfg(verus_only)]
use super::*;
#[cfg(verus_only)]
use vstd::prelude::{View as _, *};

pub use crate::moving_core::waiters::Woken;
use crate::moving_core::waiters::{Number, Table};

/// Which half of a source an operation uses.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Reading and accepting.
    Read,
    /// Writing and connecting.
    Write,
}

#[cfg_attr(verus_only, verus_verify)]
const READY: u32 = 1;
#[cfg_attr(verus_only, verus_verify)]
const CLOSED: u32 = 2;
#[cfg_attr(verus_only, verus_verify)]
const URGENT: u32 = 4;
#[cfg_attr(verus_only, verus_verify)]
const WAITING: u32 = 8;
/// The watch failed or ended.
#[cfg_attr(verus_only, verus_verify)]
const BROKEN: u32 = 16;
/// Edges are counted in the rest of the word.
#[cfg_attr(verus_only, verus_verify)]
const EDGE: u32 = 32;

/// What an edge says besides that the side is ready.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Default)]
pub struct Signs {
    /// The stream had ended.
    pub closed: bool,
    /// Urgent data can cut a read short.
    pub urgent: bool,
    /// There will be no further edge, because the source is not watched.
    pub broken: bool,
}

/// Size test for the plain TCP shortcut. The caller must also check `Seen::trusts_short`.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (0 < count < asked && count < 1073741824)))]
pub(crate) fn is_short(count: usize, asked: usize) -> bool {
    #[cfg(verus_only)]
    proof! { assert(1usize << 30 == 1073741824) by(bit_vector); }
    0 < count && count < asked && count < 1 << 30
}

/// The word as an operation saw it before it began.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen(u32);

#[cfg_attr(verus_only, verus_verify)]
impl Seen {
    /// Whether a short transfer means that nothing is left. Not after the end, which came in
    /// the same edge, and not with urgent data.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == (self.bits() & 2 == 0 && self.bits() & 4 == 0)))]
    pub fn trusts_short(self) -> bool {
        #[cfg(verus_only)]
        proof! {
            let w = self.0;
            assert((w & (2u32 | 4) == 0) == (w & 2 == 0 && w & 4 == 0)) by(bit_vector);
        }
        self.0 & (CLOSED | URGENT) == 0
    }
    /// Whether nobody watches the source.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == (self.bits() & 16 != 0)))]
    pub fn is_broken(self) -> bool {
        self.0 & BROKEN != 0
    }
}

// The decisions about a word. Verus has no contract for `then_some`.

#[cfg_attr(verus_only, verus_spec(out => ensures out == ready(word)))]
fn is_ready(word: u32) -> bool {
    word & READY != 0
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    (out is Some) == ready(word), out is Some ==> out->0.bits() == word,
))]
pub(crate) fn snapshot(word: u32) -> Option<Seen> {
    if is_ready(word) {
        Some(Seen(word))
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == waits(word)))]
fn has_waiters(word: u32) -> bool {
    word & WAITING != 0
}

#[cfg_attr(verus_only, verus_spec(out => ensures ready(out), waits(out) == waits(word), reported(word, out, signs),
    out / 32 == if word / 32 == 0x7ff_ffff { 0 } else { word / 32 + 1 }))]
pub(crate) fn after_edge(word: u32, signs: Signs) -> u32 {
    let closed = if signs.closed { CLOSED } else { 0 };
    let urgent = if signs.urgent { URGENT } else { 0 };
    let broken = if signs.broken { BROKEN } else { 0 };
    #[cfg(verus_only)]
    proof! { edge_bits(word, word.wrapping_add(EDGE), closed, urgent, broken); }
    word.wrapping_add(EDGE) | READY | closed | urgent | broken
}

/// None if an edge came after `seen` (fewer than 2^27 edges). Waiter changes do not matter.
#[cfg_attr(verus_only, verus_spec(out => ensures out == if word / 32 == seen.bits() / 32 { Some(word & !1) } else { None::<u32> }))]
pub(crate) fn after_nothing_left(word: u32, seen: Seen) -> Option<u32> {
    if word / EDGE == seen.0 / EDGE {
        Some(word & !READY)
    } else {
        None
    }
}

/// None if nobody has to wait.
#[cfg_attr(verus_only, verus_spec(out => ensures out == if ready(word) { None::<u32> } else { Some(word | 8) }))]
pub(crate) fn with_waiter(word: u32) -> Option<u32> {
    if is_ready(word) {
        None
    } else {
        Some(word | WAITING)
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == word & !8))]
fn without_waiters(word: u32) -> u32 {
    word & !WAITING
}

/// What can happen to a word.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
enum Step {
    Edge(Signs),
    /// An operation that began at this word found nothing, or not enough.
    NothingLeft(Seen),
    Waiter,
    NoWaiter,
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out is Some ==> acts(step.kind(), word, out->0),
    match step { Step::Edge(signs) => out is Some && reported(word, out->0, signs), _ => true },
    match step { Step::NothingLeft(s) => (out is Some) == (word / 32 == s.bits() / 32), _ => true },
    step is NoWaiter ==> out is Some,
    step is Waiter ==> out is Some == !ready(word),
))]
fn after(word: u32, step: Step) -> Option<u32> {
    match step {
        Step::Edge(signs) => Some(after_edge(word, signs)),
        Step::NothingLeft(seen) => after_nothing_left(word, seen),
        Step::Waiter => with_waiter(word),
        Step::NoWaiter => Some(without_waiters(word)),
    }
}

/// The place of an operation in the row of its side. [`Readiness::leave`] is its only end,
/// because its waiter can still be there.
#[must_use = "its waiter may still be there"]
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug)]
pub struct Ticket {
    side: Side,
    number: Number,
}

#[cfg(verus_only)]
verus! {
pub type Store<W> = Option<(storage::Table<W>, storage::Table<W>, Option<W>)>;

impl Ticket {
    pub closed spec fn names<W>(self, side: Side, previous: Option<Ticket>, waiter: W, store: Store<W>) -> bool {
        let number = match previous { Some(t) => Some(t.number), None => None };
        let (before, after, replaced) = store->0;
        &&& self.side == side
        &&& store is Some
        &&& after.stored(&before, side as int, number, waiter, (self.number, replaced))
    }
}
impl Seen {
    pub closed spec fn bits(self) -> u32 { self.0 }
}
impl Step {
    // Which rule that is.
    spec fn kind(self) -> Kind {
        match self {
            Step::Edge(_) => Kind::Edge,
            Step::NothingLeft(seen) => Kind::NothingLeft(seen.0),
            Step::Waiter => Kind::Waiter,
            Step::NoWaiter => Kind::NoWaiter,
        }
    }
}
impl<W> Readiness<W> {
    pub closed spec fn is_sound(&self) -> bool { self.words[0].is_sound() && self.words[1].is_sound() && self.table.guards(self.words[0].k(), self.words[1].k()) }
    pub closed spec fn k(&self, side: Side) -> Ids { self.words[side as int].k() }
}
}

/// Both sides of one source.
#[cfg_attr(verus_only, verus_verify, verifier::reject_recursive_types(W))]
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

/// A callback shared among registrations, invoked once per admitted socket.
#[doc(hidden)]
#[cfg_attr(verus_only, verus_verify, verifier::external_body)]
pub struct Release(std::sync::Arc<Box<dyn Fn() + Send + Sync>>);

impl Clone for Release {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl Release {
    pub fn new(release: impl Fn() + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(Box::new(release)))
    }

    pub fn run(&self) {
        (self.0)();
    }
}

#[cfg(not(ritsu_core_model))]
#[cfg_attr(verus_only, verus_verify)]
#[cfg_attr(not(unix), allow(dead_code))] // The Windows facade uses it; the prototype has no sockets there.
pub(crate) struct Held(pub(crate) Release);

#[cfg(not(ritsu_core_model))]
impl Drop for Held {
    fn drop(&mut self) {
        self.0.run();
    }
}

#[cfg(all(unix, not(ritsu_core_model)))]
impl<W> Readiness<W> {
    pub(crate) fn with_table(table: Mutex<Table<W>>) -> Self {
        Self {
            words: [AtomicU32::new(0), AtomicU32::new(0)],
            table,
        }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<W> Readiness<W> {
    #[cfg_attr(verus_only, verus_spec(out => requires self.is_sound(), ensures *out == self.words[side as int], out.is_sound(), out.k() == self.k(side)))]
    fn word(&self, side: Side) -> &AtomicU32 {
        &self.words[side as usize]
    }

    #[cfg_attr(verus_only, verus_spec(out => requires self.is_sound(), ensures out.is_whole(self.k(Side::Read), self.k(Side::Write)), out.is_settled(), out.may_step()))]
    fn lock(&self) -> MutexGuard<'_, Table<W>> {
        // Keep user callbacks outside the lock. Poison is fatal, not a valid table.
        #[cfg(all(feature = "runtime-debug", not(ritsu_model)))]
        return crate::debug::locks::lock(
            &self.table,
            crate::debug::locks::Class::Registration,
            false,
            || {},
        );
        #[cfg(not(all(feature = "runtime-debug", not(ritsu_model))))]
        self.table.lock().unwrap()
    }

    /// Before that each side has to be settled. Nothing below ends the lock in another way.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound(), table.is_whole(self.k(Side::Read), self.k(Side::Write)), table.is_settled()))]
    fn unlock(&self, table: MutexGuard<'_, Table<W>>) {
        #[cfg(verus_only)]
        proof_with! { Ghost(self.k(Side::Read)), Ghost(self.k(Side::Write)) }
        crate::moving_core::sys::release(table);
    }

    /// Whether the watch failed or ended.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    pub fn is_broken(&self) -> bool {
        Seen(self.read(Side::Read)).is_broken()
    }

    // One atomic operation each.

    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    fn read(&self, side: Side) -> u32 {
        self.word(side).load(SeqCst)
    }

    /// Returns the word before, or the present one if the step does not fit it.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out =>
        with Tracked(hand): Tracked<&mut Hand>
        requires self.is_sound(), old(hand).may(step.kind(), self.k(side)),
        ensures match out {
            Ok(before) => final(hand).did(step.kind(), self.k(side), *old(hand), before),
            Err(now) => *final(hand) == *old(hand) && !(step is Edge) && !(step is NoWaiter)
                && match step { Step::NothingLeft(s) => now / 32 != s.bits() / 32, _ => true },
        },
    ))]
    fn change(&self, side: Side, step: Step) -> Result<u32, u32> {
        let mut seen = self.read(side);
        #[cfg_attr(verus_only, verus_spec(invariant self.is_sound(), *hand == *old(hand), hand.may(step.kind(), self.k(side))))]
        loop {
            let Some(next) = after(seen, step) else {
                return Err(seen);
            };
            #[cfg(verus_only)]
            proof_with! { Tracked(hand), Ghost(step.kind()) }
            let changed = self.word(side).compare_exchange(seen, next, SeqCst, SeqCst);
            match changed {
                Ok(_) => return Ok(seen),
                Err(now) => seen = now,
            }
        }
    }

    /// With the lock, after a waiter has gone.
    #[cfg_attr(verus_only, verus_spec(
        requires self.is_sound(), old(table).is_whole(self.k(Side::Read), self.k(Side::Write)), old(table).may_settle(side as int),
        ensures final(table).is_whole(self.k(Side::Read), self.k(Side::Write)), final(table).is_settled(),
            final(table).rows == old(table).rows,
    ))]
    fn settle(&self, side: Side, table: &mut MutexGuard<'_, Table<W>>) {
        if table.is_empty(side) {
            #[cfg(verus_only)]
            proof_decl! { let tracked mut hand = table.hands.borrow_mut().lend(side as int); }
            #[cfg(verus_only)]
            proof_with! { Tracked(&mut hand) }
            let _changed = self.change(side, Step::NoWaiter);
            #[cfg(verus_only)]
            proof! { table.hands.borrow_mut().back(side as int, hand); }
        }
    }

    /// The kernel reported something. Change the word, then take the waiters under the lock.
    #[cfg_attr(verus_only, verus_spec(out =>
        with Tracked(batch): Tracked<&mut Ghost<Batch<W>>>
        requires self.is_sound(),
        ensures final(batch)@ == Some((side, signs, out.values())),
    ))]
    pub fn edge(&self, side: Side, signs: Signs) -> Woken<W> {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut hand = Hand::empty(); }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut hand) }
        let before = self.change(side, Step::Edge(signs));
        if !before.is_ok_and(has_waiters) {
            // Otherwise it owes a look under the lock.
            #[cfg(verus_only)]
            proof! { assert(hand.edge is None); *batch = Ghost(Some((side, signs, Seq::empty()))); }
            return Woken::Nobody;
        }
        let mut table = self.lock();
        #[cfg(verus_only)]
        proof! {
            *batch = Ghost(Some((side, signs, table.rows.values(side as int))));
            table.edge_has_come(side as int, hand);
        }
        let woken = table.take_all(side);
        self.settle(side, &mut table);
        self.unlock(table);
        woken
    }

    /// The source lock may still be held. Only collect here.
    #[cfg_attr(verus_only, verus_spec(
        with Tracked(read): Tracked<&mut Ghost<Batch<W>>>, Tracked(write): Tracked<&mut Ghost<Batch<W>>>
        requires self.is_sound(),
        ensures final(out)@ == old(out)@ + contents(final(read)@) + contents(final(write)@),
            final(read)@ == (if readable { Some((Side::Read, signs, contents(final(read)@))) } else { None }),
            final(write)@ == (if writable { Some((Side::Write, Signs { urgent: false, ..signs }, contents(final(write)@))) } else { None }),
    ))]
    pub(crate) fn report(&self, readable: bool, writable: bool, signs: Signs, out: &mut Vec<W>) {
        #[cfg(verus_only)]
        proof! { *read = Ghost(None); *write = Ghost(None); }
        if readable {
            #[cfg(verus_only)]
            proof_with! { Tracked(read) }
            let batch = self.edge(Side::Read, signs);
            batch.append(out);
        }
        if writable {
            let signs = Signs {
                urgent: false,
                ..signs
            };
            #[cfg(verus_only)]
            proof_with! { Tracked(write) }
            let batch = self.edge(Side::Write, signs);
            batch.append(out);
        }
    }

    /// Registration failed or the owner went away. Run outside driver locks.
    #[cfg_attr(verus_only, verus_spec(
        with Tracked(read): Tracked<&mut Ghost<Batch<W>>>, Tracked(write): Tracked<&mut Ghost<Batch<W>>>, Tracked(sent): Tracked<&mut Ghost<Seq<W>>>
        requires self.is_sound(), forall|f: F, w: W| f.requires((w,)),
        ensures final(sent)@ == old(sent)@ + contents(final(read)@) + contents(final(write)@),
            final(read)@ == Some((Side::Read, Signs { broken: true, closed: false, urgent: false }, contents(final(read)@))),
            final(write)@ == Some((Side::Write, Signs { broken: true, closed: false, urgent: false }, contents(final(write)@))),
    ))]
    pub(crate) fn end_watch<F: FnMut(W)>(&self, mut wake: F) {
        let signs = Signs {
            broken: true,
            closed: false,
            urgent: false,
        };
        #[cfg(verus_only)]
        proof_with! { Tracked(read) }
        let readers = self.edge(Side::Read, signs);
        #[cfg(verus_only)]
        proof_with! { Tracked(sent) }
        readers.wake(&mut wake);
        #[cfg(verus_only)]
        proof_with! { Tracked(write) }
        let writers = self.edge(Side::Write, signs);
        #[cfg(verus_only)]
        proof_with! { Tracked(sent) }
        writers.wake(wake);
    }

    /// Whether an operation may run.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    pub fn may_try(&self, side: Side) -> Option<Seen> {
        snapshot(self.read(side))
    }

    /// An operation that would block, or a short transfer, has shown that nothing is left. An
    /// edge that came after `seen` is kept, provided the snapshot belongs to this side of this
    /// source and fewer than 2^27 reports separate the snapshot and the clear.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    pub fn nothing_left(&self, side: Side, seen: Seen) {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut hand = Hand::empty(); }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut hand) }
        let _changed = self.change(side, Step::NothingLeft(seen));
        #[cfg(verus_only)]
        proof! {
            match _changed {
                Ok(word) => assert(word / 32 == seen.bits() / 32),
                Err(word) => assert(word / 32 != seen.bits() / 32),
            }
        }
    }

    /// Wait as the only operation of a side, without a ticket. Returns whether it has to. The
    /// value that `waiter` replaces is dropped without the lock, and so is `waiter` if it does not.
    /// It is made before the lock, because a copy of a waker can be code of a user.
    #[must_use = "if not, it has to try again"]
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    pub fn wait_alone(&self, side: Side, waiter: W) -> bool {
        let Some(mut table) = self.enter(side) else {
            return false;
        };
        let old = table.put_alone(side, waiter);
        #[cfg(verus_only)]
        proof! { table.row_has_changed(side as int); }
        self.unlock(table);
        drop(old);
        true
    }

    /// Wait as one of several, at the end of the row, or in place of its own waiter that is still
    /// there. Refused if the side is ready. Then the old ticket stays as it is.
    #[must_use = "if not, it has to try again"]
    #[cfg_attr(verus_only, verus_spec(out =>
        with Tracked(store): Tracked<&mut Ghost<Store<W>>>
        requires self.is_sound(),
        ensures if out {
            (*final(ticket)) is Some && (*final(ticket))->0.names(side, *old(ticket), waiter, final(store)@)
        } else { *final(ticket) == *old(ticket) && final(store)@ is None },
    ))]
    pub fn wait(&self, side: Side, ticket: &mut Option<Ticket>, waiter: W) -> bool {
        #[cfg(verus_only)]
        proof! { *store = Ghost(None); }
        let Some(mut table) = self.enter(side) else {
            return false;
        };
        #[cfg(verus_only)]
        proof_decl! { let ghost before = table.rows; }
        let number = match ticket {
            Some(ticket) => Some(ticket.number),
            None => None,
        };
        let (number, old) = table.put(side, number, waiter);
        #[cfg(verus_only)]
        proof! {
            table.row_has_changed(side as int);
            *store = Ghost(Some((before, table.rows, old)));
        }
        self.unlock(table);
        *ticket = Some(Ticket { side, number });
        drop(old);
        true
    }

    /// Announce a waiter, who has to be stored before the lock ends. None if the side is ready.
    ///
    /// An edge changes the word before it looks for waiters under this lock. So either it finds
    /// the new one, or the exchange here finds the side ready.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(),
        ensures out is Some ==> out->0.is_whole(self.k(Side::Read), self.k(Side::Write)) && out->0.is_open(side as int),
    ))]
    fn enter(&self, side: Side) -> Option<MutexGuard<'_, Table<W>>> {
        let mut table = self.lock();
        if !self.announce(side, &mut table) {
            self.unlock(table);
            return None;
        }
        Some(table)
    }

    /// With the lock. Only the proof uses the table here.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), old(_table).is_whole(self.k(Side::Read), self.k(Side::Write)), old(_table).is_settled(), old(_table).may_step(),
        ensures
            final(_table).is_whole(self.k(Side::Read), self.k(Side::Write)),
            if out { final(_table).is_open(side as int) } else { final(_table).is_settled() },
    ))]
    fn announce(&self, side: Side, _table: &mut MutexGuard<'_, Table<W>>) -> bool {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut hand = _table.hands.borrow_mut().lend(side as int); }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut hand) }
        let changed = self.change(side, Step::Waiter);
        #[cfg(verus_only)]
        proof! { _table.hands.borrow_mut().back(side as int, hand); }
        changed.is_ok()
    }

    /// The end of an operation that waited, with any result or without one. Takes its waiter out
    /// if no edge did.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    pub fn leave(&self, ticket: Ticket) {
        let Ticket { side, number } = ticket;
        if !has_waiters(self.read(side)) {
            return;
        }
        let mut table = self.lock();
        let own = table.remove(side, number);
        #[cfg(verus_only)]
        proof! { table.row_has_changed(side as int); }
        self.settle(side, &mut table);
        self.unlock(table);
        // Code of a user.
        drop(own);
    }
}
