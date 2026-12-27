// Changing a resident payload preserves the free chain and stale-key history.
verus! {
proof fn value_frame<T>(v:Seq<Cell<T>>,next:Seq<Cell<T>>,free:Option<usize>,
    chain:Seq<usize>,live:Set<usize>,k:usize)
    requires state(v,free,chain,live),live.contains(k),next.len()==v.len(),
        next[k as int].value.is_some(),next[k as int].generation==v[k as int].generation,
        next[k as int].next==v[k as int].next,
        forall|i:int| 0<=i<v.len() && i!=k ==> #[trigger] next[i]==v[i],
    ensures state(next,free,chain,live),
        forall|i:usize,g:u64| #[trigger] expired(v,chain,i,g) ==> expired(next,chain,i,g),
{
    assert forall|j:int| 0<=j<chain.len() implies #[trigger] linked_cell(next,chain,j) by {
        assert(linked_cell(v,chain,j));
        assert(chain[j]!=k);
        assert(next[chain[j] as int]==v[chain[j] as int]);
    }
    assert forall|i:usize| #[trigger] live.contains(i)==
        (i<next.len() && next[i as int].value.is_some()) by {
        assert(live.contains(i)==(i<v.len() && v[i as int].value.is_some()));
    }
    assert forall|i:usize| i<next.len() && !chain.contains(i) implies (
        #[trigger] next[i as int].next.is_none() &&
        (next[i as int].value.is_none() ==> next[i as int].generation==u64::MAX)) by {
        assert(v[i as int].next.is_none());
    }
    assert forall|i:usize,g:u64| #[trigger] expired(v,chain,i,g) implies
        expired(next,chain,i,g) by {
        if i!=k {assert(next[i as int]==v[i as int]);}
    }
}
}
