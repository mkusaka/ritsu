#![feature(proc_macro_hygiene)]
#[path = "../src/idle_steps.rs"]
mod steps;
use std::collections::VecDeque;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
fn borrow<T, F: Fn(&T) -> bool>(queue: &mut VecDeque<T>, removed: &mut Vec<T>, expired: F)
    -> (out: Option<T>)
    requires
        forall|i: int| 0 <= i < old(queue)@.len() ==> expired.requires((&old(queue)@[i],)),
        forall|i: int, j: int| 0 <= i <= j < old(queue)@.len()
            && expired.ensures((&old(queue)@[i],), false)
            ==> !expired.ensures((&old(queue)@[j],), true),
        old(queue)@.no_duplicates(),
    ensures
        match out {
            Some(item) => {
                &&& !expired.ensures((&item,), true)
                &&& !final(queue)@.contains(item)
                &&& old(removed)@ + old(queue)@ == final(removed)@ + final(queue)@.push(item)
            },
            None => final(queue)@.len() == 0 && old(removed)@ + old(queue)@ == final(removed)@,
        },
{
    expire(queue, removed, expired);
    let ghost rest = queue@;
    let ghost start = removed@.len() - old(removed)@.len();
    proof {
        assert(0 <= start <= old(queue)@.len());
        assert forall|k: int| 0 <= k < rest.len() implies rest[k] == old(queue)@[start + k] by {
            let pos = removed@.len() + k;
            assert((removed@ + rest)[pos] == rest[k]);
            assert((old(removed)@ + old(queue)@)[pos] == old(queue)@[start + k]);
        }
        if rest.len() > 0 {
            assert(rest[0] == old(queue)@[start]);
            assert(rest.last() == old(queue)@.last());
            assert(!expired.ensures((&rest.last(),), true));
        }
    }
    let out = checkout(queue);
    proof {
        if out.is_some() {
            let item = out.unwrap();
            assert(item == rest.last());
            assert forall|i: int| 0 <= i < queue@.len() implies queue@[i] != item by {
                assert(queue@[i] == rest[i]);
                assert(rest[i] == old(queue)@[start + i]);
                assert(old(queue)@[start + i] != old(queue)@[old(queue)@.len() - 1]);
            }
        } else {
            assert(removed@ + rest =~= removed@);
        }
    }
    out
}
}
