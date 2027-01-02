//! Units that several callers share, with a line for those that wait. A scope has one for its
//! tasks, one for its bytes and one for its blocking jobs.
//!
//! - **First come, first served.** Nobody passes a call that waits, also if a smaller one behind
//!   it would fit. So a large call is served once enough units come back.
//! - The units are given to a waiting call when they come back and not when it is polled again.
//!   A call that is dropped after that passes them on. **One that is only kept, neither polled nor
//!   dropped, holds them**, and others wait for those units.
//! - No code of a user runs under the lock.
//!
//! Runtime submissions and scope grants use this same line. Failed delivery refunds a reservation.
//!
//! **With a stock** a room serves callers that mostly take one unit, such as the tasks of a
//! runtime. Each part, one for each worker, keeps some free units in a word of its own. So
//! a unit that is taken and given back at the same part changes only that word, twice.
//!
//! | Step | Rule |
//! | --- | --- |
//! | Take one | From the word of the part. If it has none, take some from the room under the lock |
//! | The room has none either | Collect what all parts have, under the lock |
//! | Still nothing | Refuse, but only if no unit came back while it looked. Otherwise look again |
//! | Give one back | To the word if its checked credit wins. If full, stopped or raced, settle in the room |
//! | Somebody waits | All words are stopped. Nobody takes from or caches a return in a stopped word |
//!
//! So the strict order holds here too, and a unit is refused only if at some moment of the call
//! all were taken or given to somebody in the line. The number of units in a word changes
//! together with a count of the returns. If all words are empty twice in a row with the same counts,
//! then they were all empty between the two looks. Under the lock nothing else puts units there.
use crate::{
    base::budget,
    sys::sync::{
        atomic::{
            AtomicU64,
            Ordering::{AcqRel, Acquire},
        },
        Mutex, MutexGuard,
    },
    task::Later,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    future::Future,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{Arc, Weak},
    task::{ready, Context, Poll, Wake, Waker},
};

#[path = "room/line.rs"]
mod line;

/// Why a call for units ended without them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoRoom {
    /// The scope was closed.
    Closed,
    /// The call asks for more than there can ever be.
    TooLarge,
    /// The time of the scope is over.
    Late,
}

impl fmt::Display for NoRoom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "the scope is closed",
            Self::TooLarge => "more than the limit of the scope",
            Self::Late => "the time of the scope is over",
        })
    }
}

impl std::error::Error for NoRoom {}

struct State {
    free: usize,
    closed: bool,
    /// The number of the next call that waits.
    next: u64,
    waiting: BTreeMap<u64, (usize, Delivery)>,
    #[cfg(feature = "counters")]
    waits: u64,
    /// Calls that have their units and were not polled since.
    served: BTreeSet<u64>,
    /// Calls of [`Room::closed`].
    watching: BTreeMap<u64, Waker>,
}

impl State {
    fn take(&mut self, units: usize) -> bool {
        line::take(&self.waiting, self.closed, &mut self.free, units)
    }
}

/// The units are in the lower bits. Then follow the sign that the word is stopped, and the count of
/// the returns, which may overflow.
type StockWord<'a> = &'a AtomicU64;
#[path = "room/stock_word.rs"]
mod stock_word;
#[cfg(all(test, not(ritsu_model)))]
use stock_word::STOPPED;
use stock_word::{cache_credit, RESTART, UNITS};
const MAX_BATCH: usize = 32;

/// The free units of one part. Two of them on one cache line would slow each other down.
#[derive(Default)]
#[repr(align(128))]
struct Part(AtomicU64);

impl Part {
    /// The latest value, also of another thread that has no other order with this one.
    fn look(&self) -> u64 {
        self.0.fetch_or(0, AcqRel)
    }

    /// Returns the value before, also if there is no change.
    fn change(&self, next: impl Fn(u64) -> Option<u64>) -> u64 {
        let mut word = self.0.load(Acquire);
        while let Some(new) = next(word) {
            match self.0.compare_exchange(word, new, AcqRel, Acquire) {
                Ok(_) => break,
                Err(now) => word = now,
            }
        }
        word
    }

    fn take(&self) -> bool {
        stock_word::debit(self.change(stock_word::debit)).is_some()
    }

    /// Take all units, and stop the word or not.
    fn clear(&self, stopped: bool) -> usize {
        let before = self.change(|word| Some(stock_word::clear(word, stopped)));
        (before & UNITS) as usize
    }
}

/// What the parts have, see the module.
struct Stock {
    parts: Box<[Part]>,
    /// How many move between the room and a part at once.
    batch: usize,
}

impl Stock {
    /// Take what is there.
    fn collect(&self) -> usize {
        self.parts
            .iter()
            .filter(|part| part.look() & UNITS > 0)
            .map(|part| part.clear(false))
            .sum()
    }

    /// As [`Self::collect`]. Nothing means that all parts were empty at one moment.
    fn collect_or_prove(&self) -> usize {
        let mut before = None;
        loop {
            let found = self.collect();
            if found > 0 {
                return found;
            }
            let now: Vec<_> = self.parts.iter().map(Part::look).collect();
            if now.iter().all(|word| word & UNITS == 0) {
                if before.as_ref() == Some(&now) {
                    return 0;
                }
                before = Some(now);
            }
        }
    }

    fn stop(&self) -> usize {
        self.parts.iter().map(|part| part.clear(true)).sum()
    }
}

/// See the module.
pub struct Room {
    most: usize,
    state: Mutex<State>,
    stock: Option<Stock>,
}

impl Room {
    /// Room for this many units.
    pub fn new(most: usize) -> Self {
        Self {
            most,
            state: Mutex::new(State {
                free: most,
                closed: false,
                next: 0,
                waiting: BTreeMap::new(),
                #[cfg(feature = "counters")]
                waits: 0,
                served: BTreeSet::new(),
                watching: BTreeMap::new(),
            }),
            stock: None,
        }
    }

    /// A room in which this many parts keep units near them.
    pub fn with_stock(most: usize, parts: usize) -> Self {
        // With a small room most calls would find nothing in their part otherwise.
        Self::with_batch(most, parts, (most / (8 * parts)).min(MAX_BATCH))
    }

    /// The same with a fixed batch for tests. The batch is at least one.
    /// Above the 31-bit stock range it has the same ceiling as `with_stock`.
    pub fn with_batch(most: usize, parts: usize, batch: usize) -> Self {
        // Several callers can miss before the first refill. Their batches add
        // up in one word, so fitting a single batch is not sufficient.
        let ceiling = if most > UNITS as usize {
            MAX_BATCH
        } else {
            most.max(1)
        };
        Self {
            stock: Some(Stock {
                parts: (0..parts).map(|_| Part::default()).collect(),
                batch: batch.clamp(1, ceiling),
            }),
            ..Self::new(most)
        }
    }

    /// Take one unit without waiting, as [`Self::try_take`] does.
    ///
    /// # Panics
    /// Panics without such a part.
    #[inline]
    pub fn try_take_at(&self, part: usize) -> bool {
        self.stock().parts[part].take() || self.refill(part)
    }

    /// Give one unit back that was taken before, at whatever part.
    ///
    /// # Panics
    /// Panics without such a part.
    #[inline]
    pub fn give_back_at(&self, part: usize) -> Later {
        let stock = self.stock();
        if cache_credit(&mut &stock.parts[part].0, 1, Some(2 * stock.batch as u64)) {
            Later::default()
        } else {
            self.settle(part)
        }
    }

    fn stock(&self) -> &Stock {
        self.stock.as_ref().expect("this room has no parts")
    }

    #[cold]
    fn refill(&self, part: usize) -> bool {
        let stock = self.stock();
        let mut state = self.state.lock().unwrap();
        if self.is_stopped(&state) {
            return false;
        }
        if state.free == 0 {
            state.free = stock.collect_or_prove();
        }
        let Some(credit) = line::refill_credit(&mut state.free, stock.batch) else {
            return false;
        };
        if credit != 0 && !cache_credit(&mut &stock.parts[part].0, credit, None) {
            // Only the caller's unit moved; the proposed batch never entered the part.
            state.free += credit as usize;
        }
        true
    }

    /// The returned unit did not enter the part. Collect the part as well.
    #[cold]
    fn settle(&self, part: usize) -> Later {
        let state = self.state.lock().unwrap();
        let stopped = self.is_stopped(&state);
        let units = self.stock().parts[part].clear(stopped);
        self.serve(state, units + 1)
    }

    fn is_stopped(&self, state: &State) -> bool {
        !line::may_take(&state.waiting, state.closed)
    }

    /// Serve the line and end the lock. Parts that were stopped for the line go on without one.
    fn serve(&self, mut state: MutexGuard<'_, State>, units: usize) -> Later {
        let before = self.is_stopped(&state);
        let State {
            waiting,
            served,
            free,
            ..
        } = &mut *state;
        let wake = line::release(waiting, served, free, units);
        self.go_on(before, &state);
        drop(state);
        wake.into_iter().map(Delivery::defer).collect()
    }

    fn leave(&self, number: u64, units: usize) -> (Vec<Delivery>, Option<Waker>) {
        let mut state = self.state.lock().unwrap();
        let stopped = self.is_stopped(&state);
        let State {
            waiting,
            served,
            free,
            ..
        } = &mut *state;
        let (wake, old) = line::leave(waiting, served, free, number, units);
        self.go_on(stopped, &state);
        (wake, old.map(|(_, call)| call.waker))
    }

    /// The line was not empty before, or the room was closed.
    fn go_on(&self, stopped: bool, state: &State) {
        if let Some(stock) = self.stock.as_ref().filter(|_| stopped) {
            if !self.is_stopped(state) {
                for part in &stock.parts {
                    part.0.fetch_and(RESTART, AcqRel);
                }
            }
        }
    }

    #[cfg(feature = "counters")]
    pub(crate) fn sample(
        &self,
        sample: &mut crate::metrics::Sample,
    ) -> (usize, std::collections::HashSet<*const ()>) {
        let state = self.state.lock().unwrap();
        sample.waiting = state.waiting.len();
        sample.waits = state.waits;
        let mut callers = std::collections::HashSet::new();
        if sample.waiting >= self.most {
            callers.extend(state.waiting.values().map(|(_, call)| call.waker.data()));
        }
        (self.most, callers)
    }

    /// Units that somebody has.
    // Racing stock samples do not supply an arithmetic bound.
    #[deny(clippy::arithmetic_side_effects)]
    pub fn used(&self) -> usize {
        let state = self.state.lock().unwrap();
        let stock = self.stock.iter().flat_map(|stock| &stock.parts);
        // A moving unit can be counted twice. Even the sum of free units can overflow.
        stock.fold(self.most.saturating_sub(state.free), |used, part| {
            used.saturating_sub((part.look() & UNITS) as usize)
        })
    }

    /// Take only unreserved units, without passing a waiter.
    pub fn try_take(&self, units: usize) -> bool {
        let mut state = self.state.lock().unwrap();
        if let Some(stock) = self.stock.as_ref().filter(|_| !self.is_stopped(&state)) {
            // Nothing leaves the room meanwhile. So these units are enough at one moment, or
            // too few at the moment of the last look.
            while state.free < units {
                match stock.collect_or_prove() {
                    0 => return false,
                    found => state.free += found,
                }
            }
        }
        state.take(units)
    }

    /// Wait for units.
    pub fn take(self: &Arc<Self>, units: usize) -> Take {
        Take {
            room: self.clone(),
            units,
            place: None,
        }
    }

    /// Wait for the close. This is not in the line.
    pub(crate) fn closed(&self) -> Closed<'_> {
        Closed(self, None)
    }

    /// Give units back that were taken before. The result tells those who got them.
    pub fn give_back(&self, units: usize) -> Later {
        self.serve(self.state.lock().unwrap(), units)
    }

    /// Give out nothing any more. Calls that wait end with an error, and the result tells them. Units
    /// that were given out stay valid.
    pub fn close(&self) -> Later {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        if let Some(stock) = &self.stock {
            state.free += stock.stop();
        }
        let watching = std::mem::take(&mut state.watching);
        let waiting = line::close(&mut state.waiting);
        drop(state);
        let waiting = waiting.into_values().map(|(_, call)| call.waker);
        waiting.chain(watching.into_values()).collect()
    }
}

// Later calls by value outside the lock. A panicking waker may already have
// collected or dropped the ticket: only a still-served number can refund.
struct Delivery {
    room: Weak<Room>,
    number: u64,
    units: usize,
    waker: Waker,
}

impl Delivery {
    fn defer(self) -> Waker {
        Arc::new(self).into()
    }
}

impl Wake for Delivery {
    fn wake(self: Arc<Self>) {
        let Some(first) = Arc::into_inner(self) else {
            return;
        };
        let mut pending = std::collections::VecDeque::new();
        let mut next = Some(first);
        while let Some(Self {
            room,
            number,
            units,
            waker,
        }) = next
        {
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| waker.wake())) {
                crate::task::discard(panic);
                if let Some(room) = room.upgrade() {
                    let (wake, old) = room.leave(number, units);
                    pending.extend(wake);
                    crate::task::discard(old);
                }
            }
            next = pending.pop_front();
        }
    }
}

/// See [`Room::closed`].
pub(crate) struct Closed<'a>(&'a Room, Option<u64>);

impl Future for Closed<'_> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let waker = context.waker().clone();
        let mut state = self.0.state.lock().unwrap();
        if state.closed {
            return Poll::Ready(());
        }
        let number = self.1.unwrap_or(state.next);
        if self.1.is_none() {
            state.next = number.checked_add(1).expect("observer numbers exhausted");
        }
        let old = state.watching.insert(number, waker);
        drop(state);
        self.1 = Some(number);
        crate::task::discard(old);
        Poll::Pending
    }
}

impl Drop for Closed<'_> {
    fn drop(&mut self) {
        if let Some(number) = self.1 {
            let old = self.0.state.lock().unwrap().watching.remove(&number);
            crate::task::discard(old);
        }
    }
}

/// Waits for units. It joins the line with its first poll. Dropping it leaves the line, and
/// units that it was given go to the next one.
#[must_use = "it waits only when it is polled"]
pub struct Take {
    room: Arc<Room>,
    units: usize,
    /// Its number while it is in the line or served.
    place: Option<u64>,
}

impl Future for Take {
    type Output = Result<(), NoRoom>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        if this.units > this.room.most {
            return Poll::Ready(Err(NoRoom::TooLarge));
        }
        if this.place.is_none() {
            // Before it takes anything. A call that waits is served by others and never yields.
            ready!(budget::poll_available(context));
            if this.room.try_take(this.units) {
                budget::spend();
                return Poll::Ready(Ok(()));
            }
        }
        let mut waker = context.waker().clone();
        let delivery = |number, waker| Delivery {
            room: Arc::downgrade(&this.room),
            number,
            units: this.units,
            waker,
        };
        let mut state = this.room.state.lock().unwrap();
        if let Some(number) = this.place {
            let unused =
                match line::rebind_waiter(&mut state.waiting, number, delivery(number, waker)) {
                    Ok(old) => {
                        drop(state);
                        crate::task::discard(old);
                        // The destructor can select, refund or close this ticket. Only park a live one.
                        state = this.room.state.lock().unwrap();
                        if state.waiting.contains_key(&number) {
                            return Poll::Pending;
                        }
                        None
                    }
                    Err(unused) => Some(unused.waker),
                };
            this.place = None;
            let claimed = line::claim(&mut state.served, number);
            if claimed || state.closed {
                drop(state);
                crate::task::discard(unused);
                if claimed {
                    budget::spend();
                    return Poll::Ready(Ok(()));
                }
                return Poll::Ready(Err(NoRoom::Closed));
            }
            // The refunded number cannot come back. Use the ordinary fresh enrollment below.
            waker = match unused {
                Some(waker) => waker,
                None => {
                    drop(state);
                    let waker = context.waker().clone();
                    state = this.room.state.lock().unwrap();
                    waker
                }
            };
        }

        if state.closed {
            drop(state);
            crate::task::discard(waker);
            return Poll::Ready(Err(NoRoom::Closed));
        }
        // From here on every unit that comes back goes through the lock.
        let stock = this.room.stock.as_ref();
        if let Some(stock) = stock.filter(|_| !this.room.is_stopped(&state)) {
            state.free += stock.stop();
        }
        if state.take(this.units) {
            this.room.go_on(true, &state);
            drop(state);
            crate::task::discard(waker);
            budget::spend();
            return Poll::Ready(Ok(()));
        }
        if state.next == u64::MAX {
            this.room.go_on(true, &state);
            drop(state);
            crate::task::discard(waker);
            return Poll::Ready(Err(NoRoom::Closed));
        }
        let State { waiting, next, .. } = &mut *state;
        this.place = Some(line::join(
            waiting,
            next,
            this.units,
            delivery(*next, waker),
        ));
        #[cfg(feature = "counters")]
        {
            state.waits = state.waits.wrapping_add(1);
        }
        Poll::Pending
    }
}

impl Take {
    /// Leave the line, as a drop does. The result tells those who got the units. The own waker comes
    /// back too. Drop it after that, because its destructor can block.
    pub(crate) fn leave(&mut self) -> (Later, Option<Waker>) {
        let Some(number) = self.place.take() else {
            return (Later::default(), None);
        };
        let (wake, old) = self.room.leave(number, self.units);
        (wake.into_iter().map(Delivery::defer).collect(), old)
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        let (later, own) = self.leave();
        later.run();
        crate::task::discard(own);
    }
}

#[cfg(all(test, not(ritsu_model)))]
#[path = "room/model.rs"]
mod model;

#[cfg(all(test, not(ritsu_model)))]
mod tests {
    use super::*;

    #[test]
    fn stock_batch_shares_capacity_and_respects_the_packed_boundary() {
        assert_eq!(Room::with_stock(128, 2).stock().batch, 8);
        assert_eq!(Room::with_stock(1, 2).stock().batch, 1);
        let limit = UNITS as usize;
        assert_eq!(Room::with_batch(limit, 2, limit).stock().batch, limit);
        assert_eq!(
            Room::with_batch(limit + 1, 2, limit).stock().batch,
            MAX_BATCH
        );
    }

    #[test]
    fn cached_credits_refill_debit_and_return_at_the_batch_boundary() {
        let room = Room::with_batch(12, 1, 3);
        let part = &room.stock().parts[0];
        let cached = || (part.look() & UNITS) as usize;
        for n in 1..=9 {
            assert!(room.try_take_at(0));
            assert_eq!(cached(), (3 - n % 3) % 3);
            assert_eq!(room.used(), n);
        }
        for returned in 1..=6 {
            room.give_back_at(0).run();
            assert_eq!(cached(), returned);
        }
        room.give_back_at(0).run();
        assert_eq!(cached(), 0);
        assert_eq!(room.used(), 2);
    }

    #[test]
    fn collecting_stock_keeps_the_full_credit_field_after_stamp_wrap() {
        let room = Room::with_batch(UNITS as usize, 1, UNITS as usize);
        let stock = room.stock();
        // A full part can coexist with stamp zero after the return stamp wraps.
        stock.parts[0]
            .0
            .store(UNITS, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(stock.collect(), UNITS as usize);
        assert_eq!(stock.parts[0].look() & UNITS, 0);
    }

    #[test]
    fn close_includes_both_the_line_and_observers() {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        struct Calls(AtomicUsize);
        impl std::task::Wake for Calls {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Relaxed);
            }
        }
        let room = Arc::new(Room::with_batch(2, 2, 2));
        assert!(room.try_take_at(0));
        let mut take = room.take(2);
        let mut close = room.closed();
        let line = Arc::new(Calls(AtomicUsize::new(0)));
        let watch = Arc::new(Calls(AtomicUsize::new(0)));
        let first = Waker::from(line.clone());
        let second = Waker::from(watch.clone());
        let mut a = Context::from_waker(&first);
        let mut b = Context::from_waker(&second);
        assert!(Pin::new(&mut take).poll(&mut a).is_pending());
        assert!(Pin::new(&mut close).poll(&mut b).is_pending());
        let mut withdrawn = room.closed();
        assert!(Pin::new(&mut withdrawn).poll(&mut b).is_pending());
        drop(withdrawn);
        room.close().run();
        room.close().run();
        assert_eq!(line.0.load(Relaxed), 1);
        assert_eq!(watch.0.load(Relaxed), 1);
        assert_eq!(
            Pin::new(&mut take).poll(&mut a),
            Poll::Ready(Err(NoRoom::Closed))
        );
        assert!(Pin::new(&mut close).poll(&mut b).is_ready());
        room.give_back_at(1).run();
        assert_eq!(room.used(), 0);
    }

    #[test]
    #[allow(unsafe_code)]
    fn a_take_retires_the_unused_waker_after_unlocking() {
        use std::{
            cell::RefCell,
            task::{RawWaker, RawWakerVTable},
        };

        struct Probe {
            room: Arc<Room>,
            refund_on_clone: bool,
            unlocked: bool,
        }
        thread_local! {
            static PROBE: RefCell<Option<Probe>> = const { RefCell::new(None) };
        }
        fn clone(_: *const ()) -> RawWaker {
            // Model a return after the fast path missed but before taking the lock again.
            let refund = PROBE.with_borrow_mut(|probe| {
                probe.as_mut().and_then(|probe| {
                    std::mem::take(&mut probe.refund_on_clone).then(|| probe.room.clone())
                })
            });
            if let Some(room) = refund {
                room.give_back(1).run();
            }
            RawWaker::new(std::ptr::null(), &OPS)
        }
        fn retire(_: *const ()) {
            PROBE.with_borrow_mut(|probe| {
                if let Some(probe) = probe {
                    probe.unlocked = probe.room.state.try_lock().is_ok();
                }
            });
        }
        static OPS: RawWakerVTable = RawWakerVTable::new(clone, |_| {}, |_| {}, retire);

        for (served, refund_on_clone, closed, expected) in [
            (false, true, false, Ok(())),
            (true, false, false, Ok(())),
            (false, false, true, Err(NoRoom::Closed)),
            (false, false, false, Err(NoRoom::Closed)),
        ] {
            let room = Arc::new(Room::new(1));
            assert!(room.try_take(1));
            let mut take = std::pin::pin!(room.take(1));
            if served {
                assert!(take
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
                room.give_back(1).run();
            } else if closed {
                room.close().run();
            } else if !refund_on_clone {
                room.state.lock().unwrap().next = u64::MAX;
            }
            // SAFETY: the vtable ignores the pointer and uses only thread-local state.
            let waker = unsafe { Waker::from_raw(clone(std::ptr::null())) };
            // A raw waker can run code on every drop, not just when its last clone is gone.
            PROBE.set(Some(Probe {
                room: room.clone(),
                refund_on_clone,
                unlocked: false,
            }));
            assert_eq!(
                take.as_mut().poll(&mut Context::from_waker(&waker)),
                Poll::Ready(expected)
            );
            assert!(
                PROBE.take().unwrap().unlocked,
                "unused waker retired under the room lock"
            );
        }
    }

    #[test]
    fn a_refill_keeps_the_balance_for_extreme_batches() {
        for batch in [usize::MAX, 0] {
            let room = Room::with_batch((STOPPED + 1) as usize, 1, batch);
            assert!(room.try_take_at(0));
            assert_eq!(room.used(), 1);
            room.give_back_at(0).run();
            assert_eq!(room.used(), 0);
        }
    }

    #[test]
    fn a_return_at_the_low_field_limit_does_not_stop_the_part() {
        let room = Room::with_batch((UNITS + 1) as usize, 1, 32);
        // A cut after concurrent credits: all but one unit are cached, and
        // the caller owns the last unit. Skip the billions of earlier turns.
        room.state.lock().unwrap().free = 0;
        room.stock().parts[0]
            .0
            .store(UNITS, std::sync::atomic::Ordering::Release);
        room.give_back_at(0).run();
        assert_eq!(room.used(), 0);
        assert_eq!(room.stock().parts[0].look() & STOPPED, 0);
    }

    #[test]
    fn a_delayed_refill_at_the_low_field_limit_keeps_every_credit() {
        let room = Room::with_batch((UNITS + 2) as usize, 1, 32);
        // The caller missed before other refills; it now holds the room lock
        // at a cut with two unassigned units and a full packed word.
        room.state.lock().unwrap().free = 2;
        room.stock().parts[0]
            .0
            .store(UNITS, std::sync::atomic::Ordering::Release);
        assert!(room.refill(0));
        assert_eq!(room.used(), 1);
        assert_eq!(room.stock().parts[0].look() & STOPPED, 0);
    }

    #[test]
    fn refills_after_concurrent_misses_share_the_same_word() {
        let room = Room::with_batch(usize::MAX, 1, usize::MAX);
        // Three callers can all fail the fast path before any takes the lock.
        for _ in 0..3 {
            assert!(!room.stock().parts[0].take());
        }
        for _ in 0..3 {
            assert!(room.refill(0));
        }
        assert_eq!(room.used(), 3);
    }

    /// If a part stayed stopped, everything would still be right, but each call would lock.
    #[test]
    fn the_parts_work_without_the_lock_again_after_the_line() {
        let room = Arc::new(Room::with_batch(2, 2, 2));
        let stopped = || {
            let parts = &room.stock().parts;
            parts
                .iter()
                .filter(|part| part.look() & STOPPED != 0)
                .count()
        };
        assert!(room.try_take(2));
        let mut context = Context::from_waker(Waker::noop());
        for served in [false, true] {
            let mut call = Box::pin(room.take(1));
            assert!(call.as_mut().poll(&mut context).is_pending());
            assert_eq!(stopped(), 2);
            if served {
                room.give_back_at(1).run();
                assert_eq!(call.as_mut().poll(&mut context), Poll::Ready(Ok(())));
            }
            drop(call);
            assert_eq!(stopped(), 0);
        }
        assert_eq!(room.used(), 2);
        room.close().run();
        assert_eq!(stopped(), 2);
    }
}
