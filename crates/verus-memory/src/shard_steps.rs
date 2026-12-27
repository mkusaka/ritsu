// Explicit affinity is a hint. Bounds are checked independently when
// a key is presented because the source pool may have a different size.
#[cfg_attr(verus_only, verus_spec(out =>
    requires count > 0,
    ensures out < count, out == hint % count, hint < count ==> out == hint,
))]
fn lane(hint: usize, count: usize) -> usize {
    #[cfg(verus_only)]
    proof! {
        vstd::arithmetic::div_mod::lemma_mod_bound(hint as int, count as int);
        if hint < count {
            vstd::arithmetic::div_mod::lemma_small_mod(hint as nat, count as nat);
        }
    }
    hint % count
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == if index < count { Some(index) } else { None },
))]
fn route(index: usize, count: usize) -> Option<usize> {
    if index < count {
        Some(index)
    } else {
        None
    }
}
