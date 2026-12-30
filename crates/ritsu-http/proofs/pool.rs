#[path = "../src/pool_steps.rs"]
mod steps;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
fn transport_retry<T>(body: Option<T>, idempotent: bool, unanswered: bool) -> (out: Option<T>)
    ensures out == (if idempotent && unanswered { body } else { None }),
{
    let mut credit = prepare(body, idempotent);
    let out = retry_body(&mut credit, unanswered);
    let again = retry_body(&mut credit, true);
    assert(again.is_none());
    assert(body.is_none() ==> out.is_none());
    out
}

// None is a stream. Some(b) is replayable, with b true for nonempty bytes.
// Arbitrary per-hop method observations also cover a method changed to GET.
fn redirects(hops: &[(u16, bool, bool, bool, bool)], initial: Option<bool>)
{
    let mut body = initial;
    let mut i = 0;
    while i < hops.len()
        invariant
            i <= hops.len(),
            forall|k: int| 0 <= k < i && #[trigger] hops@[k].4 ==> body == Some(false),
        decreases hops.len() - i,
    {
        let (code, head, post, downgrade, moved) = hops[i];
        let empty = match body { Some(nonempty) => !nonempty, None => false };
        body = match redirect(code, head, post, downgrade, moved, empty, body) {
            Redirect::Stop => return,
            Redirect::Get => Some(false),
            Redirect::Keep(bytes) => Some(bytes),
        };
        assert(!downgrade);
        assert(moved ==> body == Some(false));
        i += 1;
    }
}
}
