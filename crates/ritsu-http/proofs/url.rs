#![feature(proc_macro_hygiene)]
#[path = "../src/url_steps.rs"]
mod steps;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
proof fn overflow(d: Seq<u8>, k: int)
    requires 0 <= k <= d.len(), decimal(d.take(k)) > 65535,
        forall|j:int| 0 <= j < d.len() ==> 48 <= #[trigger] d[j] <= 57,
    ensures decimal(d) > 65535,
    decreases d.len(),
{
    if k == d.len() {
        assert(d.take(k) =~= d);
    } else {
        assert(d.drop_last().take(k) =~= d.take(k));
        overflow(d.drop_last(), k);
        assert(d[d.len() - 1] >= 48);
    }
}

// The iterator supplies segment boundaries and a stable classification.
// Terminal dot segments contribute an ordinary empty segment. If the input
// is already normal (in particular on a second pass), every segment survives.
fn normalize<'a>(parts: &[(&'a str, usize)], Ghost(class): Ghost<spec_fn(&str) -> usize>)
    -> (kept: Vec<&'a str>)
    requires
        class("") == 0,
        forall|k: int| 0 <= k < parts.len() ==> class(#[trigger] parts@[k].0) == parts@[k].1,
    ensures
        forall|k: int| 0 <= k < kept.len() ==> class(kept@[k]) == 0,
        (forall|k: int| 0 <= k < parts.len() ==> class(#[trigger] parts@[k].0) == 0) ==>
            kept@ == parts@.map_values(|p: (&str, usize)| p.0),
{
    let mut kept = Vec::new();
    let mut i = 0;
    let ghost normal = forall|k: int| 0 <= k < parts.len() ==> class(#[trigger] parts@[k].0) == 0;
    let ghost original = parts@.map_values(|p: (&str, usize)| p.0);
    while i < parts.len()
        invariant
            i <= parts.len(),
            class("") == 0,
            forall|k: int| 0 <= k < parts.len() ==> class(#[trigger] parts@[k].0) == parts@[k].1,
            forall|k: int| 0 <= k < kept.len() ==> class(kept@[k]) == 0,
            normal ==> forall|k: int| 0 <= k < parts.len() ==> class(#[trigger] parts@[k].0) == 0,
            original == parts@.map_values(|p: (&str, usize)| p.0),
            normal ==> kept@ == original.take(i as int),
        decreases parts.len() - i,
    {
        let (part, count) = parts[i];
        push_segment(&mut kept, part, count, i + 1 == parts.len());
        proof {
            if normal {
                assert(count == 0);
                assert(original[i as int] == part);
                assert(kept@ =~= original.take(i + 1));
            }
        }
        i += 1;
    }
    assert(original.take(i as int) =~= original);
    kept
}
}
