// Move only the shorter side of the gap. For a front-side removal,
// advance the head after shifting the prefix one slot to the right.
// The proof root supplies `represents`, `prefix_gap` and `pos`.
#[cfg_attr(verus_only, verus_spec(out =>
    requires exists|q: Seq<T>| represents(old(slots)@, *old(head), *old(len), q), selected < *old(len),
    ensures *final(len) + 1 == *old(len), final(slots).len() == old(slots).len(),
        forall|q: Seq<T>| #[trigger] represents(old(slots)@, *old(head), *old(len), q) ==>
            out == Some(q[selected as int]) &&
            represents(final(slots)@, *final(head), *final(len), q.remove(selected as int)),
))]
fn erase_prefix<T>(
    slots: &mut [Option<T>],
    head: &mut usize,
    len: &mut usize,
    selected: usize,
) -> Option<T> {
    #[cfg(verus_only)]
    proof_decl! {
        let ghost cap = slots.len() as int;
        let ghost h = *head as int;
        let ghost k = selected as int;
        let ghost q = choose|q: Seq<T>| represents(slots@, *head, *len, q);
    }
    let (job, mut hole, mut i) = {
        let start = physical(*head, selected, slots.len());
        (remove(&mut slots[start]), start, selected)
    };
    #[cfg(verus_only)]
    proof! {
        assert(old(slots)@[pos(h, k, cap)] == Some(q[k]));
        assert forall|j: int| 0 <= j < cap implies #[trigger] slots@[pos(h, j, cap)]
            == if j == k || j >= *len { None } else { Some(q[j]) } by {
            if j != k {
                assert(pos(h, j, cap) != pos(h, k, cap));
                assert(old(slots)@[pos(h, j, cap)] == slots@[pos(h, j, cap)]);
            }
        }
    }
    #[cfg_attr(verus_only, verus_spec(
        invariant h == *head as int, k == selected as int, cap == old(slots).len(), *len == *old(len), slots.len() == cap,
            prefix_gap(slots@, h, *len as int, q, k, i as int),
            hole == pos(h, i as int, cap), job == Some(q[k]),
        decreases i,
    ))]
    while i > 0 {
        #[cfg(verus_only)]
        proof_decl! {
            let ghost before = slots@;
            let ghost at = i as int;
            assert(slots@[pos(h, at - 1, cap)] == Some(q[at - 1]));
            assert(slots@[pos(h, at, cap)].is_none());
            assert(pos(h, at - 1, cap) != pos(h, at, cap));
        }
        i -= 1;
        let previous = physical(*head, i, slots.len());
        let value = remove(&mut slots[previous]).unwrap();
        place(&mut slots[hole], value);
        hole = previous;
        #[cfg(verus_only)]
        proof! {
            assert forall|j: int| 0 <= j < cap implies #[trigger] slots@[pos(h, j, cap)]
                == if j == at - 1 || j >= *len { None } else if at <= j <= k { Some(q[j - 1]) } else { Some(q[j]) } by {
                if j != at && j != at - 1 {
                    assert(pos(h, j, cap) != pos(h, at - 1, cap) && pos(h, j, cap) != pos(h, at, cap));
                    assert(before[pos(h, j, cap)] == slots@[pos(h, j, cap)]);
                }
            }
        }
    }
    *head = physical(*head, 1, slots.len());
    *len -= 1;
    #[cfg(verus_only)]
    proof! {
        q.remove_ensures(k);
        assert forall|j: int| 0 <= j < cap implies #[trigger] slots@[pos(*head as int, j, cap)] ==
            if j < *len { Some(q.remove(k)[j]) } else { None } by {
            if j + 1 < cap { assert(pos(*head as int, j, cap) == pos(h, j + 1, cap)); }
            else { assert(pos(*head as int, j, cap) == pos(h, 0, cap)); }
        }
        assert forall|p: Seq<T>| #[trigger] represents(old(slots)@, *old(head), *old(len), p) implies p == q by {
            one_content(old(slots)@, *old(head), *old(len), p, q);
        }
    }
    job
}
