//! The derived checks keep some futures without polling them. A type that wakes only one
//! waiter is not enough then, unless its specification says so.
use ritsu_check::{
    sequences, shuttle, site, threads, Call, Dropped, Effort, Generate, Kept, Ledger, Rng, Spec,
    Subject,
};
use std::{
    collections::VecDeque,
    future::poll_fn,
    sync::Mutex,
    task::{Poll, Waker},
};

/// Units that calls put in and take out. HOLDS tells whether a kept call may hold up others.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Units<const HOLDS: bool>(usize);

#[derive(Clone, Copy, Debug)]
enum Op {
    Put,
    Take,
}

impl<const HOLDS: bool> Spec for Units<HOLDS> {
    type Op = Op;
    type Ret = ();
    fn step(&mut self, op: &Op) -> Option<()> {
        self.0 = match op {
            Op::Put => self.0 + 1,
            Op::Take => self.0.checked_sub(1)?,
        };
        Some(())
    }
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
    fn kept(&self, _: &Op) -> Kept {
        if HOLDS {
            Kept::HoldsAll
        } else {
            Kept::HoldsNobody
        }
    }
}
impl<const HOLDS: bool> Generate for Units<HOLDS> {
    fn initial(_: &mut Rng) -> Self {
        Self(0)
    }
    fn op(&self, rng: &mut Rng, _: u32) -> Op {
        [Op::Put, Op::Take][rng.below(2)]
    }
}

/// Each unit wakes the oldest waiter. One that goes away wakes the next.
#[derive(Default)]
struct WakesOne(Mutex<State>);
#[derive(Default)]
struct State {
    units: usize,
    waiting: VecDeque<(u64, Waker)>,
    last: u64,
}

impl State {
    // A last waker drop can yield in Shuttle. Never let another worker run
    // into this system mutex while its owner is suspended.
    fn remove(&mut self, own: Option<u64>) -> Option<(u64, Waker)> {
        let number = own?;
        let at = self.waiting.iter().position(|(id, _)| *id == number)?;
        self.waiting.remove(at)
    }
}

struct Place<'a>(&'a WakesOne, Option<u64>);
impl Drop for Place<'_> {
    fn drop(&mut self) {
        let removed;
        let next = {
            let mut state = self.0 .0.lock().unwrap();
            removed = state.remove(self.1.take());
            (state.units > 0)
                .then(|| state.waiting.pop_front())
                .flatten()
        };
        drop(removed);
        if let Some((_, waker)) = next {
            waker.wake();
        }
    }
}

impl<const HOLDS: bool> Subject<Units<HOLDS>> for WakesOne {
    fn new(_: &Units<HOLDS>, _: &Ledger) -> Self {
        Self::default()
    }
    fn start<'a>(&'a self, op: &'a Op) -> Call<'a, ()> {
        Box::pin(async move {
            let mut place = Place(self, None);
            if let Op::Put = op {
                self.0.lock().unwrap().units += 1;
                return;
            }
            poll_fn(|cx| {
                // Declare before the guard so both return paths unlock first.
                let _removed;
                let mut state = self.0.lock().unwrap();
                _removed = state.remove(place.1);
                if state.units > 0 {
                    state.units -= 1;
                    return Poll::Ready(());
                }
                state.last += 1;
                let number = *place.1.get_or_insert(state.last);
                let at = state.waiting.partition_point(|(other, _)| *other < number);
                state.waiting.insert(at, (number, cx.waker().clone()));
                Poll::Pending
            })
            .await;
        })
    }
}

#[test]
#[should_panic(expected = "whatever the calls take that are only kept")]
fn sequences_keep_futures() {
    sequences::<Units<false>, WakesOne>(site!(sequences_keep_futures), Effort::PUSH);
}

/// The same runner as for threads of the system. Those rarely stop at the right place, so a test
/// that has to fail needs Shuttle, whose switches depend on the seed alone.
#[test]
#[cfg_attr(miri, ignore = "Shuttle switches stacks")]
#[should_panic(expected = "whatever the calls take that are only kept")]
fn threads_keep_futures() {
    shuttle::<Units<false>, WakesOne>(site!(threads_keep_futures), Effort::PUSH);
}

/// So it is only the kept futures that make the two above fail.
#[test]
fn a_type_can_say_that_it_holds_up_others() {
    let site = site!(a_type_can_say_that_it_holds_up_others);
    sequences::<Units<true>, WakesOne>(site, Effort::PUSH);
    threads::<Units<true>, WakesOne>(site, Effort::PUSH);
}
