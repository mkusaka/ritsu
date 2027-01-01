//! Compose the native attempt cut with HTTP's admission cut. The mark and
//! result must refer to the same poll; wrappers still have to preserve them.
#![feature(proc_macro_hygiene)]
#[path = "../../ritsu-core-proto/proofs/support/source_attempt.rs"]
mod native;
#[path = "../src/client_steps.rs"]
mod steps;
#[path = "../src/transport_steps.rs"]
mod transport_steps;
#[path = "../../verus-async/proofs/shared/poll.rs"]
mod poll;
#[path = "support/look.rs"]
mod source;
use native::{attempt::Receipt, io, Io, Readiness, Side, Watch};
use poll::{Reason, Sample, Use};
use std::{sync::Arc, task::Poll};
use steps::{observe, Phase};
use transport_steps::{look, Look};
use vstd::prelude::*;
fn main() {}

#[verus_spec(permitted =>
    requires forall|op: &mut F, s: &S| runner.1.requires((op, s)),
             forall|r: &Arc<Readiness>, w: &()| wait.requires((r, w)),
    ensures permitted ==> socket.marked && !woken && reusable && buffered_empty,
)]
fn from_source<S: Watch, F, T>(socket: &Io<S>, runner: (&mut F, impl Fn(&mut F, &S) -> io::Result<usize>),
    wait: impl FnMut(&Arc<Readiness>, &()) -> bool, woken: bool, connection: T,
    reusable: bool, buffered_empty: bool) -> bool
{
    proof_decl! { let tracked mut receipt = Receipt { empty: None }; }
    let drained = |_: &usize| false;
    proof_with! { Tracked(&mut receipt) }
    let read = socket.attempt(&(), Side::Read, wait, runner, drained);
    proof_decl! { let ghost sample = match read {
        Poll::Ready(Ok(_)) => Sample::Input,
        Poll::Ready(Err(_)) => Sample::Failed,
        Poll::Pending => if receipt.empty.is_some() && !woken {
            Sample::ConfirmedEmpty
        } else {
            Sample::Pending(Reason::Waiting, None)
        },
    }; }
    let verdict = look(read, woken, socket.marked);
    proof! {
        // The attempt receipt says nothing about registration or delivery.
        if verdict is Empty { poll::safety((), sample, source::report(verdict), Use::Reuse); }
    }
    let checked = observe(Phase::Answered, reusable, buffered_empty, verdict, connection);
    proof! {
        assert(checked.idle.is_some() ==> sample == Sample::<()>::ConfirmedEmpty
            && receipt.empty.is_some() && receipt.empty.unwrap().would_block());
    }
    checked.is_idle()
}

// A Ritsu mark surrounding a foreign poll conveys no evidence about its cache.
#[verus_spec(permitted => ensures !permitted)]
fn foreign_pending<T>(connection: T, woken: bool, reusable: bool, buffered_empty: bool) -> bool {
    let verdict = look::<Result<usize, ()>>(Poll::Pending, woken, false);
    proof! { assert(verdict is Unknown); }
    observe(Phase::Answered, reusable, buffered_empty, verdict, connection).is_idle()
}
