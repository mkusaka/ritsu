//! The operation owns the writer and batch across caller cancellation.
use std::task::Poll;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Done<W, E> {
    pub(super) io: W,
    pub(super) buffer: Vec<u8>,
    pub(super) result: Result<(), E>,
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Slot<W, F> {
    Idle(W),
    Busy(F),
    /// Moving into a send, or permanently unavailable after a panic.
    Vacant,
}

#[cfg(verus_only)]
verus! {
pub(super) uninterp spec fn batch<F>(f: F) -> Seq<u8>;
// Includes unreported progress inside the current transport write.
pub(super) uninterp spec fn cursor<F>(f: F) -> int;
pub(super) uninterp spec fn wire<F>(f: F) -> Seq<u8>;
pub(super) uninterp spec fn identity<F>(f: F) -> int;

pub(super) open spec fn valid<F>(f: F) -> bool {
    0 <= cursor(f) <= batch(f).len()
}
pub(super) open spec fn whole<F>(f: F) -> Seq<u8> {
    wire(f) + batch(f).skip(cursor(f))
}
pub(super) open spec fn retained<F>(a: F, b: F) -> bool {
    valid(b) && identity(b) == identity(a) && batch(b) == batch(a)
    && cursor(a) <= cursor(b) && wire(a).is_prefix_of(wire(b)) && whole(b) == whole(a)
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Operation<W, E, C>: Sized {
    #[cfg_attr(verus_only, verus_spec(out =>
        requires valid(*old(self)),
        ensures match out {
            Poll::Pending => valid(*final(self)) && identity(*final(self)) == identity(*old(self))
                && batch(*final(self)) == batch(*old(self)) && cursor(*old(self)) <= cursor(*final(self))
                && wire(*final(self)) == wire(*old(self)) + batch(*old(self)).subrange(cursor(*old(self)), cursor(*final(self))),
            Poll::Ready(done) => done.buffer@ == batch(*old(self))
                && (done.result.is_ok() ==> wire(done.io) == whole(*old(self))),
        },
    ))]
    fn progress(&mut self, context: C) -> Poll<Done<W, E>>;
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires *old(slot) == Slot::Busy(initial(*old(slot))), valid(initial(*old(slot))),
    ensures match out {
        Poll::Pending => match *final(slot) {
            Slot::Busy(next) => retained(initial(*old(slot)), next),
            _ => false,
        },
        Poll::Ready((bytes, result)) => match *final(slot) {
            Slot::Idle(io) => bytes@ == batch(initial(*old(slot)))
                && (result.is_ok() ==> wire(io) == whole(initial(*old(slot)))),
            _ => false,
        },
    },
))]
pub(super) fn advance<W, E, C, F: Operation<W, E, C>>(
    slot: &mut Slot<W, F>,
    context: C,
) -> Poll<(Vec<u8>, Result<(), E>)> {
    let Slot::Busy(operation) = slot else {
        unreachable!()
    };
    match operation.progress(context) {
        Poll::Pending => {
            #[cfg(verus_only)]
            proof! {
                let a = initial(*old(slot));
                let b = *operation;
                let part = batch(a).subrange(cursor(a), cursor(b));
                assert(batch(a).skip(cursor(a)) =~= part + batch(b).skip(cursor(b)));
                assert(wire(a).is_prefix_of(wire(b)));
                assert(whole(b) == whole(a));
            }
            Poll::Pending
        }
        Poll::Ready(done) => {
            *slot = Slot::Idle(done.io);
            Poll::Ready((done.buffer, done.result))
        }
    }
}

#[cfg(verus_only)]
verus! {
pub(super) open spec fn initial<W,F>(s: Slot<W,F>) -> F {
    match s { Slot::Busy(f) => f, _ => arbitrary() }
}
}
