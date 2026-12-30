#![feature(proc_macro_hygiene)]
include!("shared/connect.rs");

verus! {
// Consume the same pure step as both start sites. Indices distinguish duplicate addresses.
fn order(a: &[std::net::SocketAddr]) -> (out: Vec<usize>)
    requires a.len() > 0,
    ensures
        out.len() == a.len(), out@.no_duplicates(),
        forall|i:int| 0 <= i < out.len() ==> #[trigger] out@[i] < a.len(),
        forall|i:usize| i < a.len() ==> out@.contains(i),
        out.len() > 0 && out@[0] == 0,
        forall|i:int,j:int| 0 <= i < j < out.len() && v6(a@[out@[i] as int]) == v6(a@[out@[j] as int]) ==> out@[i] < out@[j],
        forall|j:int| 0 <= j < a.len() && v6(#[trigger] a@[j]) != v6(a@[0]) ==>
            out.len() >= 2 && v6(a@[out@[1] as int]) != v6(a@[0]) && out@[1] <= j,
{
    let mut cursor = Order::new(a[0]);
    let mut out = Vec::<usize>::new();
    loop
        invariant
            a.len() > 0, cursor.preferred <= a.len(), cursor.fallback <= a.len(),
            out@.no_duplicates(),
            forall|i:int| 0 <= i < out.len() ==> #[trigger] out@[i] < a.len(),
            forall|i:usize| i < a.len() ==> (#[trigger] out@.contains(i) <==> !cursor.left(a@, i as int)),
            out.len() == 0 ==> cursor.prefer_v6 == v6(a@[0]),
            out.len() > 0 ==> out@[0] == 0,
            out.len() == 1 ==> cursor.prefer_v6 != v6(a@[0]),
            forall|i:int,j:int| 0 <= i < j < out.len() && v6(a@[out@[i] as int]) == v6(a@[out@[j] as int]) ==> out@[i] < out@[j],
            forall|i:int,j:int| 0 <= i < out.len() && cursor.left(a@, j) && v6(a@[out@[i] as int]) == v6(a@[j]) ==> out@[i] < j,
            forall|j:int| 0 <= j < a.len() && v6(#[trigger] a@[j]) != v6(a@[0]) ==>
                out.len() < 2 || (v6(a@[out@[1] as int]) != v6(a@[0]) && out@[1] <= j),
        decreases 2 * a.len() - cursor.preferred - cursor.fallback,
    {
        let Some((i, next)) = cursor.next(a) else {
            proof {
                let indices = Seq::new(a@.len(), |k:int| k as usize);
                assert(indices.no_duplicates());
                assert(out@.to_set() =~= indices.to_set()) by {
                    assert forall|k:usize| out@.contains(k) <==> indices.contains(k) by {
                        if k < a.len() { assert(indices[k as int] == k); }
                    }
                }
                indices.unique_seq_to_set();
                out@.unique_seq_to_set();
                assert(out@.contains(0usize));
                assert forall|j:int| 0 <= j < a.len() && v6(#[trigger] a@[j]) != v6(a@[0]) implies out.len() >= 2 by {
                    assert(out@.contains(j as usize));
                }
            }
            return out;
        };
        proof {
            assert(!out@.contains(i));
            if out.len() == 0 {
                assert(!out@.contains(0usize));
                assert(cursor.left(a@, 0));
                assert(i == 0);
            }
            if out.len() == 1 {
                assert forall|j:int| 0 <= j < a.len() && v6(#[trigger] a@[j]) != v6(a@[0]) implies
                    v6(a@[i as int]) != v6(a@[0]) && i <= j by {
                    assert(!out@.contains(j as usize));
                    assert(cursor.left(a@, j));
                }
            }
            assert forall|j:usize| j < a.len() implies (#[trigger] out@.push(i).contains(j) <==> !next.left(a@, j as int)) by {
                vstd::seq_lib::lemma_seq_contains_after_push(out@, i, j);
            }
        }
        out.push(i);
        cursor = next;
    }
}
}
