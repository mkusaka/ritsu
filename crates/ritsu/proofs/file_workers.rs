include!("groups.rs");
verus! {
// Each live worker owns a distinct completion right. A thread drops
// its receiver reference before spending that right. This proof assumes
// that Rust destruction order and checks the latch and waiter transfer.
fn owner_exit<W>(q:&mut BTreeMap<u128,W>,left:&mut usize,id:usize,
    Ghost(active):Ghost<Set<usize>>, Ghost(receivers):Ghost<Set<usize>>)
    ->(out:Option<BTreeMap<u128,W>>)
    requires btree_map_wf(old(q)), active.len()==*old(left),
        active.contains(id),receivers.subset_of(active),!receivers.contains(id),
    ensures
        *final(left)==active.remove(id).len(),
        receivers.subset_of(active.remove(id)),
        out.is_some() <==> active.remove(id).is_empty(),
        out.is_some() ==> receivers.is_empty() && out.unwrap()@==old(q)@ && final(q)@.is_empty(),
        out.is_none() ==> final(q)@==old(q)@,
{
    assert(active.len()>0);
    assert(receivers.subset_of(active.remove(id)));
    let result=complete(q,left);
    if cfg!(duplicate_exit_control) {let _=complete(q,left);}
    if *left==0 {
        assert(active.remove(id).is_empty());
        assert(receivers =~= Set::<usize>::empty());
    }
    result
}
}
