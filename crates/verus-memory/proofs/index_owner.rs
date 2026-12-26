// Strip affinity and close bits to reuse the six-phase cell partition.
include!("packed.rs");
verus! {
spec fn raw_id(x:u8) -> u8 { if x>=128 {(x-128) as u8} else {x} }
spec fn plain(b:[u8;8])->[u8;8] {
    [raw_id(b[0]), raw_id(b[1]), raw_id(b[2]), raw_id(b[3]),
     raw_id(b[4]), raw_id(b[5]), raw_id(b[6]), len(b) as u8]
}
spec fn ids(b:[u8;8])->Seq<u8> { contents(plain(b)) }
spec fn live_word(bits:u8,b:[u8;8],slots:Map<u8,Phase>)->bool {
    valid(b) && partition(bits,plain(b),slots)
}
proof fn projection(b:[u8;8])
    requires valid(b),
    ensures ids(b).len() == len(b),
        forall |j:int| 0<=j<len(b) ==> #[trigger] ids(b)[j] == raw_id(contents(b)[j]),
{
    assert forall |j:int| 0<=j<len(b) implies #[trigger] ids(b)[j] == raw_id(contents(b)[j]) by {
        assert(0<=j<=6);
        assert(plain(b)[j] == raw_id(b[j]));
    }
}
proof fn same(bits:u8, b:[u8;8], out:[u8;8], slots:Map<u8,Phase>)
    requires live_word(bits,b,slots), valid(out), ids(b)==ids(out),
    ensures live_word(bits,out,slots)
{
    projection(out);
}

fn closed_cut(b:[u8;8], Ghost(bits):Ghost<u8>, Ghost(slots):Ghost<Map<u8,Phase>>)->(out:[u8;8])
    requires live_word(bits,b,slots),
    ensures live_word(bits,out,slots), closed(out), ids(out)==ids(b),contents(out)==contents(b),
        closed(b) ==> out == b,
{
    let out = seal(b);
    proof {
        projection(b);
        projection(out);
        assert(ids(out) =~= ids(b));
        same(bits,b,out,slots);
    }
    out
}

// The submitter still owns a rejected box. Only close can defeat
// publication after the cell has been initialized.
fn publish_index(b:[u8;8],id:u8,local:bool,Ghost(bits):Ghost<u8>,Ghost(slots):Ghost<Map<u8,Phase>>)
    ->(out:([u8;8],bool,u64))
    requires live_word(bits,b,slots), id<7, slots[id] == Phase::Initialized,
    ensures out.1 == !closed(b),out.2==spec_u64_from_le_bytes(out.0@),
        out.1 ==> out.2==stamp(spec_u64_from_le_bytes(b@),if local {(id+128) as u8} else {id}),
        out.1 ==> len(out.0)==len(b)+1,
        out.1 ==> contents(out.0)==contents(b).push(if local {(id+128) as u8} else {id}),
        out.1 ==> !closed(out.0) && (local || !blocked(out.0)),
        out.1 ==> live_word(bits,out.0,slots.insert(id,Phase::Published)),
        !out.1 ==> out.0 == b && live_word(bits,b,slots.insert(id,Phase::Returned)),
{
    let result = offer_equivalent(b,id,local);
    proof {
        let all = set![0u8,1u8,2u8,3u8,4u8,5u8,6u8];
        let existing = ids(b).to_set();
        assert(all.len()==7);
        assert forall |x:u8| existing.insert(id).contains(x) implies #[trigger] all.contains(x) by {
            assert(x<7);
        }
        vstd::set_lib::lemma_len_subset(existing.insert(id),all);
        ids(b).unique_seq_to_set();
        assert(existing.insert(id).len() == existing.len()+1);
        projection(b);
        if result.1 {
            projection(result.0);
            assert(contents(b).len() == len(b));
            assert(contents(result.0) == contents(b).push(if local {(id+128) as u8} else {id}));
            assert(contents(result.0).len() == len(result.0));
            assert(len(result.0)==len(b)+1);
            if !local {
                assert(contents(result.0)[len(b)]==id);
                assert(result.0[len(b)]==id);
            }
            assert forall|j:int| 0<=j<ids(result.0).len() implies
               #[trigger] ids(result.0)[j] == ids(b).push(id)[j] by {
                if j==len(b) {
                    assert(contents(result.0)[j] == if local { (id+128) as u8 } else {id});
                } else {
                    assert(contents(result.0)[j] == contents(b)[j]);
                    assert(ids(b)[j] == raw_id(contents(b)[j]));
                }
            }
            assert(ids(result.0) =~= ids(b).push(id));
            ids(b).lemma_push_to_set_commute(id);
            assert(ids(result.0).no_duplicates());
            preserve(bits,plain(b),slots,bits,plain(result.0),id,Phase::Published);
        } else {
            preserve(bits,plain(b),slots,bits,plain(b),id,Phase::Returned);
        }
    }
    result
}

proof fn remove_index(bits:u8,b:[u8;8],slots:Map<u8,Phase>,out:[u8;8],i:int)
    requires live_word(bits,b,slots), valid(out), 0<=i<len(b),
        contents(out)==contents(b).remove(i),
    ensures live_word(bits,out,slots.insert(raw_id(b[i]),Phase::Claimed)),
        raw_id(b[i])<7, slots[raw_id(b[i])] == Phase::Published,
{
    projection(b);
    projection(out);
    contents(b).remove_ensures(i);
    let id=raw_id(b[i]);
    assert(ids(b)[i] == id);
    assert(ids(b).to_set().contains(id));
    assert forall |j:int| 0<=j<ids(out).len() implies
        #[trigger] ids(out)[j] == ids(b)[if j<i {j} else {j+1}] by {
        assert(contents(b).remove(i)[j] == contents(b)[if j<i {j} else {j+1}]);
        assert(contents(out)[j] == contents(b)[if j<i {j} else {j+1}]);
        assert(ids(b)[if j<i {j} else {j+1}] == raw_id(contents(out)[j]));
    }
    assert forall|x:int,y:int| 0<=x<ids(out).len() && 0<=y<ids(out).len() && x!=y implies #[trigger] ids(out)[x]!=#[trigger] ids(out)[y] by {
        let p = if x<i {x} else {x+1};
        let q = if y<i {y} else {y+1};
        assert(ids(out)[x]==ids(b)[p]);
        assert(ids(out)[y]==ids(b)[q]);
        assert(ids(b)[p]!=ids(b)[q]);
    }
    assert(ids(out).no_duplicates());
    assert(!ids(out).to_set().contains(id));
    assert(ids(b).to_set() =~= ids(out).to_set().insert(id)) by {
        assert forall |j:int| 0<=j<ids(b).len() && j!=i implies
            #[trigger] ids(b)[j] == ids(out)[if j<i {j} else {j-1}] by {}
    }
    assert forall |v:u8| ids(out).to_set().contains(v) implies v<7 by {
        assert(ids(b).to_set().contains(v));
    }
    assert(id<7 && slots[id] == Phase::Published);
    preserve(bits,plain(b),slots,bits,plain(out),id,Phase::Claimed);
}

fn take_index(b:[u8;8],steal:bool,Ghost(bits):Ghost<u8>,Ghost(slots):Ghost<Map<u8,Phase>>)
    -> (out:([u8;8],Option<u8>))
    requires live_word(bits,b,slots),
    ensures out.1.is_some() ==> out.1.unwrap()<7 && slots[out.1.unwrap()]==Phase::Published
        && live_word(bits,out.0,slots.insert(out.1.unwrap(),Phase::Claimed)),
        out.1.is_none() ==> out.0 == b,
{
    if steal {
        let taken=thief(b);
        proof {
            if taken.1.is_some() {
                let i = choose|i:usize| #[trigger] chosen(b,i)
                    && taken.1 == Some(b[i as int])
                    && contents(taken.0) == contents(b).remove(i as int);
                remove_index(bits,b,slots,taken.0,i as int);
            }
        }
        taken
    } else {
        let taken=owner(b);
        proof {
            if taken.1.is_some() {
                assert(contents(taken.0) =~= contents(b).remove(0));
                remove_index(bits,b,slots,taken.0,0);
            }
        }
        taken
    }
}
}
