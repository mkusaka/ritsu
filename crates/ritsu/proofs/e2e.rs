//! Executable witness for one logical generation. The included harnesses
//! verify the production decision bodies at their ordinary Rust signatures.
#![allow(dead_code)]
mod task {
    include!("../../verus-async/proofs/executable.rs");
}
mod channel {
    include!("../../verus-memory/proofs/publication.rs");
    verus! {
        pub struct Cell<T> { inner: Slot<T> }
        impl<T> Cell<T> {
            pub closed spec fn empty(self) -> bool { self.inner == Slot::<T>::Empty }
            pub closed spec fn contains(self, x: Option<T>) -> bool {
                match x {
                    None => self.inner == Slot::<T>::Closed,
                    Some(v) => self.inner == Slot::Full(v),
                }
            }
            pub fn new() -> (c: Self)
                ensures c.empty(),
            { Cell { inner: Slot::Empty } }

            pub fn register_check(&mut self) -> (pending: bool)
                requires old(self).empty(),
                ensures pending, final(self).empty(),
            {
                matches!(take(&mut self.inner), Err(TryTakeError::Empty))
            }

            pub fn resolve(&mut self, x: Option<T>)
                requires old(self).empty(),
                ensures final(self).contains(x),
            {
                match x {
                    Some(v) => { let _ = publish(&mut self.inner, v); }
                    None => { let _ = close(&mut self.inner); }
                }
            }

            pub fn consume(&mut self, Ghost(x): Ghost<Option<T>>) -> (out: Option<T>)
                requires old(self).contains(x),
                ensures out == x, final(self).contains(None),
            {
                match take(&mut self.inner) {
                    Ok(v) => Some(v),
                    Err(_) => None,
                }
            }
        }
    }
}

mod parent {
    include!("../../verus-async/proofs/rights.rs");
    verus! {
        // Resolve, model the sender's destructor, and observe through the latest waker.
        pub fn join<T>(value: Result<Option<T>, ()>) -> (out: Result<Option<T>, ()>)
            ensures out == value,
        {
            let mut slot = Slot::Waiting(Some(1u8));
            let _ = observe(&mut slot, Some(2u8));
            let woken = finish(&mut slot, value);
            assert(woken == Ok(Some(2u8)));
            let ignored = finish(&mut slot, Err(()));
            assert(ignored == Err(Err(())));
            let (result, _) = observe(&mut slot, None);
            assert(slot == Slot::<Result<Option<T>, ()>, u8>::Taken);
            match result {
                Slot::Finished(v) => v,
                _ => { assert(false); Err(()) }
            }
        }
    }
}

use vstd::prelude::*;
use task::{apply, retire, State, Event, Effect};
include!("../../verus-async/src/waiter.rs");
include!("../src/turn.rs");
macro_rules! checks {
    (pub fn register<W>($c:ident: &mut Option<W>, $w:ident: W) -> Option<W> $reg:block
     pub fn claim<W>($s:ident: &mut Option<W>) -> Option<W> $take:block) => {
        verus! {
            fn register<W>($c:&mut Option<W>, $w:W) -> (out: Option<W>)
                ensures out == *old($c), *final($c) == Some($w),
            $reg
            fn claim<W>($s:&mut Option<W>) -> (out: Option<W>)
                ensures out == *old($s), *final($s) == None::<W>,
            $take
        }
    };
    ($t:item fn choose($r:ident: bool, $q:ident: bool) -> Turn $body:block) => {
        verus! {
            $t
            fn select_turn($r: bool, $q: bool) -> (out: Turn)
                ensures (out == Turn::Task) <==> (!$r && $q),
            $body
        }
    }
}
waiter_transitions!(checks);
define_turn!(checks);

verus! {
fn begin(state: State, ticket: bool) -> (next: State)
    requires state == State::Queued, ticket,
    ensures next == State::Running,
{
    let turn = select_turn(false, ticket);
    assert(turn == Turn::Task);
    let (next, effect, extra) = apply(state, Event::Begin);
    assert(effect == Effect::Poll && !extra);
    next
}

fn deliver(waiter: &mut Option<u8>, state: State) -> (out:(State,bool))
    requires *old(waiter) == Some(2u8), state == State::Idle || state == State::Running,
    ensures
        *final(waiter) == None::<u8>,
        state == State::Idle ==> out == (State::Queued, true),
        state == State::Running ==> out == (State::Notified, false),
{
    let claimed = claim(waiter);
    assert(claimed == Some(2u8));
    let (next, _, enqueue) = apply(state, Event::Wake);
    (next, enqueue)
}

enum Timing { Early, Registered, InPoll, Parked }

// One source resolution. None means that the sole sender was dropped.
// The parent receives exactly the child's result, even if the payload is non-Copy.
fn path<T>(value: Option<T>, timing: Timing, cancel_in_flight: bool)
    -> (out: Result<Option<T>,()>)
    ensures out == Ok(value),
{
    let ghost expected = value;
    let mut slot = channel::Cell::new();
    let mut waiter: Option<u8> = None;
    let mut state = begin(State::Queued, true);
    match timing {
        Timing::Early => {
            slot.resolve(value);
            let absent = claim(&mut waiter);
            assert(absent == None::<u8>);
            let _ = register(&mut waiter, 2);
        },
        Timing::Registered => {
            let _ = register(&mut waiter, 2);
            slot.resolve(value);
            let (s, _) = deliver(&mut waiter, state);
            state = s;
        },
        Timing::InPoll | Timing::Parked => {
            let _ = register(&mut waiter, 2);
            let pending = slot.register_check();
            assert(pending);
            let (queued, inserted) = match timing {
                Timing::InPoll => {
                    slot.resolve(value);
                    let (s, _) = deliver(&mut waiter, state);
                    let (q, _, ticket) = apply(s, Event::Pending);
                    (q, ticket)
                },
                _ => {
                    let (idle, _, extra) = apply(state, Event::Pending);
                    assert(!extra);
                    slot.resolve(value);
                    deliver(&mut waiter, idle)
                },
            };
            assert(inserted);
            let (coalesced, _, duplicate) = apply(queued, Event::Wake);
            assert(!duplicate);
            state = begin(coalesced, inserted);
            let _ = register(&mut waiter, 2);
        },
    }
    if cancel_in_flight {
        let (s, _, extra) = apply(state, Event::Cancel);
        assert(s == State::Cancelling && !extra);
        state = s;
    }
    let result = slot.consume(Ghost(expected));
    let _ = claim(&mut waiter);
    let joined = parent::join(Ok(result));
    let (done, effect, extra) = apply(state, Event::Ready);
    assert(done == State::Terminal && !extra && effect == Effect::Complete);
    let terminal = retire(done);
    let (stale, _, duplicate) = apply(terminal, Event::Wake);
    assert(stale == State::Terminal && !duplicate);
    joined
}

enum Stop { BeforePoll, Pending, DuringPoll, Shutdown, Panic }

fn withdrawal<T>(stop: Stop) -> (out:Result<Option<T>,()>)
    ensures out == Err(()),
{
    let mut waiter: Option<u8> = None;
    let state = match stop {
        Stop::BeforePoll => {
            let (s, _, extra) = apply(State::Queued, Event::Cancel);
            assert(!extra);
            let (done, effect, _) = apply(s, Event::Begin);
            assert(effect != Effect::Poll);
            done
        },
        _ => {
            let running = begin(State::Queued, true);
            let _ = register(&mut waiter, 2);
            if matches!(stop, Stop::Panic) {
                running
            } else if matches!(stop, Stop::DuringPoll) {
                let (s, _, _) = apply(running, Event::Cancel);
                let (done, effect, _) = apply(s, Event::Pending);
                assert(effect == Effect::Drop);
                done
            } else {
                let (idle, _, _) = apply(running, Event::Pending);
                if matches!(stop, Stop::Shutdown) {
                    idle
                } else {
                    let (s, _, extra) = apply(idle, Event::Cancel);
                    assert(extra);
                    s
                }
            }
        },
    };
    let terminal = retire(state);
    let _ = claim(&mut waiter);
    let (stale, effect, extra) = apply(terminal, Event::Wake);
    assert(stale == State::Terminal && !extra && effect == Effect::None);
    parent::join(Err(()))
}
}
mod fifo {
    include!("../../verus-memory/proofs/tickets.rs");
    verus! {
        pub fn roundtrip(id: u8) -> (out: u8)
            ensures out == id,
        {
            let empty = [0u8; 8];
            let full = append(empty, id);
            let closed_queue = seal(full);
            assert(contents(empty).len() == 0);
            assert(contents(closed_queue)[0] == id);
            assert(len(closed_queue) == 1);
            assert(closed_queue@[0] == closed_queue[0]);
            let drained = remove(closed_queue);
            assert(closed(drained) && len(drained) == 0);
            assert(contents(closed_queue)[0] == closed_queue[0]);
            closed_queue[0]
        }
    }
}
mod credits {
    include!("permits.rs");
    verus! {
        pub fn pass(cancel_first: bool) -> (free: usize)
            ensures free == 1,
        {
            // The parent owns the sole permit. The child waits behind an
            // optional predecessor that abandons its selected grant.
            let (f, r, o) = give_back(1, 0, 0, 1, false, true);
            let (f, r, o) = if cancel_first {
                give_back(1, f, r, o, true, true)
            } else { (f, r, o) };
            let (f, r, o) = observe(1, f, r, o, true);
            let (f, _, _) = give_back(1, f, r, o, false, false);
            f
        }
    }
}

verus! {
fn admitted_delivery(id: u8, timing: Timing, cancel_first: bool) -> (out: Result<Option<u8>,()>)
    ensures out == Ok(Some(id)),
{
    let value = fifo::roundtrip(id);
    let available = credits::pass(cancel_first);
    assert(available == 1);
    path(Some(value), timing, false)
}
}
fn main() {}
