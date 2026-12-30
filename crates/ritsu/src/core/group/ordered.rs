//! FIFO ownership. No suspension between receiving an output and retiring its handle.
use super::{checkpoint, Unregister};
use std::{collections::VecDeque, future::Future};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Wait<'a, H: Unregister>(pub(super) &'a mut H);
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Results<T>(pub(super) Vec<T>);

#[inline]
#[cfg_attr(verus_only, verus_spec(
    ensures final(children)@ == old(children)@.push(task),
))]
pub(super) fn add<H>(children: &mut VecDeque<H>, task: H) {
    children.push_back(task);
}

#[allow(clippy::len_zero)] // Verus specifies VecDeque::len, not is_empty or front_mut.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_none() == (old(children)@.len() == 0),
        final(children)@ == (if out.is_none() { old(children)@ } else { old(children)@.drop_first() }),
))]
pub(super) async fn join_next<H: Future + Unpin + Unregister>(
    children: &mut VecDeque<H>,
) -> Option<H::Output> {
    if children.len() == 0 {
        return None;
    }
    let child = &mut children[0];
    checkpoint().await;
    let result = {
        let wait = Wait(child);
        (&mut *wait.0).await
    };
    children.pop_front();
    Some(result)
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures final(children)@.len() == 0, out@.len() == old(children)@.len(),
))]
pub(super) async fn join_all<H: Future + Unpin + Unregister>(
    children: &mut VecDeque<H>,
) -> Vec<H::Output> {
    let mut results = Results(Vec::with_capacity(children.len()));
    #[cfg(verus_only)]
    proof_decl! { let ghost mut received = Seq::<H::Output>::empty(); }
    #[cfg_attr(verus_only, verus_spec(
        invariant results.0@ == received, results.0@.len() + children@.len() == old(children)@.len(),
            children@ == old(children)@.skip(results.0@.len() as int),
        ensures children@.len() == 0, results.0@ == received, results.0@.len() == old(children)@.len(),
        decreases children@.len(),
    ))]
    loop {
        let Some(result) = join_next(children).await else {
            break;
        };
        #[cfg(verus_only)]
        proof! { received = received.push(result); }
        results.0.push(result);
        #[cfg(verus_only)]
        proof! { assert(children@ =~= old(children)@.skip(results.0@.len() as int)); }
    }
    let mut out = Vec::new();
    std::mem::swap(&mut results.0, &mut out);
    #[cfg(verus_only)]
    proof! { assert(out@ == received); }
    out
}
