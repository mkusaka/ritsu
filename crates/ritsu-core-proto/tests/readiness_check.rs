//! Several receivers of one source, as the kernel and `source.rs` use `readiness.rs`.
#![cfg(not(miri))]
use ritsu_check::{check, Call, Dropped, Generate, Ledger, Rng, Spec, Subject};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug)]
enum Op {
    /// Two datagrams with one edge, or one if the second is None.
    Arrive(u32, Option<u32>),
    Receive,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Done,
    Received(u32),
    Ended,
}

/// What the kernel holds for a socket. Each datagram goes to one receiver, in order. There is no
/// line: one that finds the socket ready can overtake those that wait.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Inbox {
    datagrams: VecDeque<u32>,
    ended: bool,
}

impl Spec for Inbox {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        match *op {
            Op::Arrive(first, second) => {
                self.datagrams.push_back(first);
                self.datagrams.extend(second);
                Some(Ret::Done)
            }
            Op::Receive => match self.datagrams.pop_front() {
                Some(datagram) => Some(Ret::Received(datagram)),
                None => self.ended.then_some(Ret::Ended),
            },
            Op::End => {
                self.ended = true;
                Some(Ret::Done)
            }
        }
    }

    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Inbox {
    fn initial(_: &mut Rng) -> Self {
        Self::default()
    }
    fn op(&self, rng: &mut Rng, serial: u32) -> Op {
        match rng.below(20) {
            0..=4 => Op::Arrive(serial, None),
            5..=6 => Op::Arrive(serial, Some(serial + 1_000_000)),
            7..=18 => Op::Receive,
            _ => Op::End,
        }
    }
}

check!(receivers, Inbox, lib = [ritsu_core_proto, ritsu_core_loom, ritsu_core_shuttle] => {
    use lib::readiness::{Readiness, Side, Signs, Ticket};
    use std::{future::Future, pin::Pin, sync::Mutex, task::{Context, Poll, Waker}};

    #[derive(Default)]
    pub struct Real {
        readiness: Readiness<Waker>,
        kernel: Mutex<Inbox>,
    }

    /// The same steps as in `Operation`.
    struct Receive<'a>(&'a Real, Option<Ticket>);
    impl Receive<'_> {
        fn leave(&mut self) {
            if let Some(next) = self.1.take().and_then(|ticket| self.0.readiness.leave(ticket)) {
                next.wake();
            }
        }
    }
    impl Future for Receive<'_> {
        type Output = Ret;
        fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Ret> {
            let Self(real, ticket) = &mut *self;
            loop {
                let Some(seen) = real.readiness.may_try(Side::Read) else {
                    if real.readiness.wait(Side::Read, ticket, || context.waker().clone()) {
                        return Poll::Pending;
                    }
                    continue;
                };
                let result = real.kernel.lock().unwrap().step(&Op::Receive);
                match result {
                    Some(result) => {
                        self.leave();
                        return Poll::Ready(result);
                    }
                    None => real.readiness.nothing_left(Side::Read, seen),
                }
            }
        }
    }
    impl Drop for Receive<'_> {
        fn drop(&mut self) {
            self.leave();
        }
    }

    impl Subject<Inbox> for Real {
        fn new(_: &Inbox, _: &Ledger) -> Self {
            Self::default()
        }
        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                if let Op::Receive = op {
                    return Receive(self, None).await;
                }
                let closed = {
                    let mut kernel = self.kernel.lock().unwrap();
                    kernel.step(op);
                    kernel.ended
                };
                let signs = Signs { closed, ..Signs::default() };
                self.readiness.edge(Side::Read, signs).wake(Waker::wake);
                Ret::Done
            })
        }
    }
} as Real);
