//! One poll of an operation. A cached miss cannot answer a marked read.
#[cfg(not(ritsu_core_model))]
use super::away;
use super::{io, Arc, Io, Kind, Place, Poll, Readiness, Side, Waker, Watch};
#[cfg(not(ritsu_core_model))]
use std::sync::atomic::Ordering::Relaxed;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
// The witness is minted in a WouldBlock arm of this invocation, never by a waiter.
pub(crate) tracked struct Empty { kind: io::ErrorKind }
impl Empty {
    pub(crate) closed spec fn would_block(self) -> bool { self.kind is WouldBlock }
}
pub(crate) tracked struct Receipt { pub(crate) tracked empty: Option<Empty> }
}

impl<S: Watch> Io<S> {
    /// `is_drained` says of a result that the next attempt would block.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out =>
        with Tracked(receipt): Tracked<&mut Receipt>
        requires old(receipt).empty.is_none(),
            forall|op: &mut F, s: &S| runner.1.requires((op, s)),
            forall|r: &Arc<Readiness>, w: &Waker| wait.requires((r, w)),
            forall|r: &R| is_drained.requires((r,)),
        ensures final(receipt).empty.is_some() == (out is Pending && side is Read && self.marked),
            final(receipt).empty is Some ==> final(receipt).empty.unwrap().would_block(),
    ))]
    pub(crate) fn attempt<R, F>(
        &self,
        waker: &Waker,
        side: Side,
        mut wait: impl FnMut(&Arc<Readiness>, &Waker) -> bool,
        runner: (&mut F, impl Fn(&mut F, &S) -> io::Result<R>),
        is_drained: impl Fn(&R) -> bool,
    ) -> Poll<io::Result<R>> {
        let (operation, run) = runner;
        if self.place.get().is_none() {
            // Often a request has arrived with its connection. Then this saves the registration
            // and an event. If not, the kernel reports the present state after the registration,
            // so nothing that comes in between is lost.
            #[cfg_attr(verus_only, verus_spec(invariant receipt.empty.is_none(),
                forall|op: &mut F, s: &S| #[trigger] run.requires((op, s)),
            ))]
            loop {
                match run(operation, self.get_ref()) {
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    result => return Poll::Ready(result),
                }
            }
        }
        let first = match self.place() {
            Ok(first) => first,
            Err(error) => return Poll::Ready(Err(error)),
        };
        let mut moved: Option<Arc<Place>> = None;
        let mut look = matches!(side, Side::Read);
        #[cfg(verus_only)]
        proof_decl! { let tracked mut fresh: Option<Empty> = None; }
        #[cfg_attr(verus_only, verus_spec(invariant
            side is Read && !look ==> fresh.is_some(), receipt.empty.is_none(),
            fresh is Some ==> fresh.unwrap().would_block(),
            forall|r: &Arc<Readiness>, w: &Waker| wait.requires((r, w)),
            forall|op: &mut F, s: &S| #[trigger] run.requires((op, s)),
            forall|r: &R| #[trigger] is_drained.requires((r,)),
        ))]
        loop {
            let place = match &moved {
                Some(next) => &**next,
                None => first,
            };
            let readiness = &place.readiness;
            let Some(seen) = readiness.may_try(side) else {
                // The record is as old as the last events that were collected. A caller that
                // judges by this poll needs the source itself, once before the wait. The wait
                // is refused if an event came meanwhile.
                if look && self.looking() {
                    match run(operation, self.get_ref()) {
                        Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock) => {
                            #[cfg(verus_only)]
                            proof! {
                                assert(error.0 is WouldBlock);
                                fresh = Some(Empty { kind: error.0 });
                            }
                            look = false;
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        result => return Poll::Ready(result),
                    }
                    continue;
                }
                #[cfg(not(ritsu_core_model))]
                if away(&place.home) && !self.promoted.load(Relaxed) {
                    if let Err(error) = self.promote(place) {
                        return Poll::Ready(Err(error));
                    }
                }
                if wait(readiness, waker) {
                    #[cfg(feature = "runtime-debug")]
                    crate::debug::waiting(match side {
                        Side::Read => crate::debug::Wait::Readable,
                        Side::Write => crate::debug::Wait::Writable,
                    });
                    #[cfg(verus_only)]
                    proof! {
                        if side is Read && self.marked {
                            receipt.empty = fresh;
                        }
                    }
                    return Poll::Pending;
                }
                continue;
            };
            if seen.is_broken() {
                return Poll::Ready(Err(io::Error::other("the source cannot be watched")));
            }
            match run(operation, self.get_ref()) {
                Ok(result) => {
                    if is_drained(&result) && seen.trusts_short() {
                        readiness.nothing_left(side, seen);
                    }
                    return Poll::Ready(Ok(result));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if place.home.kind == Kind::Worker && place.home.is_closed() {
                        // It counts as ready for good, so every later poll comes here too.
                        let next = match self.place_after(place) {
                            Ok(next) => next,
                            Err(error) => return Poll::Ready(Err(error)),
                        };
                        moved = Some(next);
                        continue;
                    }
                    readiness.nothing_left(side, seen);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
    }
}
