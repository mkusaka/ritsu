#[cfg(verus_only)]
use super::Log;
use std::{collections::VecDeque, task::Waker};
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::iter::IteratorSpec};

#[inline(always)]
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(
    with Tracked(log): Tracked<&mut Log>
    ensures final(log).calls == old(log).calls.push(waker),
))]
fn request(waker: Waker) {
    waker.wake()
}

// The proof checks the callback body on normal return, not panic recovery.
contain! {
    #[cfg_attr(verus_only, verus_spec(
        with Tracked(log): Tracked<&mut Log>
        ensures final(log).calls == old(log).calls.push(waker),
    ))]
    pub(crate) fn call(waker: Waker) {
        #[cfg(verus_only)]
        proof_with! { Tracked(log) }
        request(waker);
    }
}

#[inline]
#[allow(
    clippy::while_let_on_iterator,
    reason = "the invariant names the remaining drain"
)]
#[cfg_attr(verus_only, verus_spec(
    with Tracked(log): Tracked<&mut Log>
    ensures final(log).calls == old(log).calls + old(batch)@, final(batch)@.len() == 0,
))]
pub(crate) fn deliver(batch: &mut Vec<Waker>) {
    if batch.len() == 1 {
        let single = batch.pop().unwrap();
        #[cfg(verus_only)]
        proof! {
            assert(old(batch)@ =~= seq![single]);
            assert(log.calls.push(single) =~= log.calls + old(batch)@);
        }
        #[cfg(verus_only)]
        proof_with! { Tracked(log) }
        call(single);
        return;
    }
    let mut pending = batch.drain(..);
    #[cfg_attr(verus_only, verus_spec(
        invariant pending.obeys_prophetic_iter_laws(),
            log.calls + pending.remaining() == old(log).calls + old(batch)@,
        ensures log.calls == old(log).calls + old(batch)@,
        decreases old(log).calls.len() + old(batch)@.len() - log.calls.len(),
    ))]
    while let Some(waker) = pending.next() {
        #[cfg(verus_only)]
        proof_with! { Tracked(log) }
        call(waker);
    }
}

#[cold]
#[cfg_attr(verus_only, verus_spec(
    with Tracked(log): Tracked<&mut Log>
    ensures final(log).calls == old(log).calls + wakers@,
))]
pub(super) fn deferred(mut wakers: VecDeque<Waker>) {
    #[cfg(verus_only)]
    proof_decl! { let ghost all = old(log).calls + wakers@; }
    #[cfg_attr(verus_only, verus_spec(
        invariant log.calls + wakers@ == all,
        ensures log.calls == all,
        decreases wakers@.len(),
    ))]
    while let Some(next) = wakers.pop_front() {
        #[cfg(verus_only)]
        proof_with! { Tracked(log) }
        call(next);
    }
}
