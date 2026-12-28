use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Complete a granted receive. `free` excludes reservations after the first pop.
#[cfg_attr(verus_only, verus_spec(count =>
    requires limit > 0, free <= old(queue)@.len(),
    ensures
        1 <= count <= limit,
        count <= free + 1,
        count == limit || count == free + 1,
        final(out)@ == old(out)@.push(first) + old(queue)@.take(count - 1),
        final(queue)@ == old(queue)@.skip(count - 1),
))]
pub(super) fn append<T>(
    queue: &mut VecDeque<T>,
    out: &mut Vec<T>,
    first: T,
    free: usize,
    limit: usize,
) -> usize {
    let extra = free.min(limit - 1);
    out.reserve(1 + extra);
    out.push(first);
    let mut moved = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            moved <= extra <= old(queue)@.len(),
            out@ == old(out)@.push(first) + old(queue)@.take(moved as int),
            queue@ == old(queue)@.skip(moved as int),
        decreases extra - moved,
    ))]
    while moved < extra {
        out.push(queue.pop_front().unwrap());
        moved += 1;
        #[cfg(verus_only)]
        proof! {
            assert(out@ =~= old(out)@.push(first) + old(queue)@.take(moved as int));
            assert(queue@ =~= old(queue)@.skip(moved as int));
        }
    }
    1 + moved
}
