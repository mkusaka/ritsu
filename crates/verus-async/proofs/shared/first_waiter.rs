use vstd::std_specs::iter::IteratorSpec;
use vstd::laws_cmp::obeys_cmp;
verus! {
spec fn first<W>(m:Map<u64,W>,key:Option<u64>)->bool {
    match key {
        Some(k)=>m.contains_key(k) && forall|j:u64| #[trigger] m.contains_key(j) ==> k<=j,
        None=>m==Map::<u64,W>::empty(),
    }
}

// Project pop_first and first_key_value through the same checked
// minimum-key query under exclusive access to the ordered map.
fn minimum<W>(parked:&BTreeMap<u64,W>)->(out:Option<u64>)
    requires btree_map_wf(parked),
    ensures first(parked@,out),
{
    let mut keys=parked.keys();
    let ghost ks=keys.remaining();
    proof {
        assert(key_obeys_cmp_spec::<u64>());
        assert(ks.unref().to_set()==parked@.dom());
        assert(increasing_seq(ks));
        assert(obeys_cmp::<u64>());
        if ks.len()>0 {
            assert(ks.unref().to_set().contains(ks.unref()[0]));
            assert forall|j:u64| #[trigger] parked@.contains_key(j) implies *ks[0]<=j by {
                assert(ks.unref().contains(j));
                let i=choose|i:int|0<=i<ks.unref().len() && ks.unref()[i]==j;
                assert(*ks[i]==j);
                if i>0 {
                    assert(<&u64 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(&ks[0],&ks[i]) is Less);
                    assert(<u64 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(ks[0],ks[i]) is Less);
                }
            }
        } else {
            assert(ks.unref() =~= Seq::<u64>::empty());
            assert(parked@ =~= Map::<u64,W>::empty());
        }
    }
    match keys.next() {
        Some(k)=>Some(*k),
        None=>None,
    }
}
}
