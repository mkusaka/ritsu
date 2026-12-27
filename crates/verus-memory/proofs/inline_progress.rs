// A closed transport has no new successful reservations after the
// capacity seal. Project away that high bit and apply the common rank.
include!("inline_overlap.rs");
include!("support/slot_progress.rs");
include!("support/free_mask.rs");
verus! {
struct State<T> {
    cells:Seq<AtomicSlot<T>>,
    ledger:Ledger,
    bytes:[u8;8],
    mask:u8,
}
spec fn draining<T>(s:State<T>)->bool {
    &&& aligned(s.cells,&s.ledger)
    &&& closed(s.bytes)
    &&& s.mask>=128
    &&& live_word(s.mask&127,s.bytes,s.ledger.auth@)
}
spec fn drained<T>(s:State<T>)->bool {
    &&& s.mask==255 && len(s.bytes)==0 && closed(s.bytes)
    &&& forall|i:int|0<=i<7 ==> #[trigger] s.cells[i].value().is_none()
    &&& forall|i:u8|i<7 ==> #[trigger] s.ledger.central@.dom().contains(i)
}

proof fn terminal<T>(s:State<T>)
    requires draining(s),debt(s.ledger.auth@)==0,
    ensures drained(s),
{
    let m=s.ledger.auth@;
    bounds(m);
    assert forall|k:u8|k<7 implies #[trigger] free_bit(s.mask&127,k) by {
        assert(m[k]==Phase::Free);
    }
    free_mask(s.mask);
    assert forall|i:int|0<=i<7 implies #[trigger] s.cells[i].value().is_none() by {
        assert(cell_ok(s.cells,m,i as u8));
        assert(m[i as u8]==Phase::Free);
    }
    assert forall|k:u8|k<7 implies #[trigger] s.ledger.central@.dom().contains(k) by {
        assert(m[k]==Phase::Free);
    }
    projection(s.bytes);
    if len(s.bytes)>0 {
        let k=ids(s.bytes)[0];
        assert(ids(s.bytes).to_set().contains(k));
        assert(m[k]==Phase::Published);
    }
}

proof fn completed<T>(r:Run,s:spec_fn(nat)->State<T>)->(end:nat)
    requires scheduled(r),forall|i:nat| #[trigger] draining(s(i)) && s(i).ledger.auth@==(r.states)(i),
    ensures forall|i:nat|i>=end ==> #[trigger] drained(s(i)),
{
    let end=finish(r,0);
    assert forall |i:nat|i>=end implies #[trigger] drained(s(i)) by {
        assert(draining(s(i)));
        assert(at(r,i)==0);
        terminal(s(i));
    }
    end
}
}

verus! {
spec fn original_inline<T>(q:&Inline<T>,i:int)->T {
    q.cells@[ids(q.bytes@)[i] as int].value().unwrap()
}

// A quiescent close may leave a full backlog. Drain it through actual
// leased exchanges, including pinned entries, in publication order.
fn drain_inline<T>(q:&mut Inline<T>)->(out:Vec<T>)
    requires ready(old(q)) || sealed_inline(old(q)),
    ensures sealed_inline(final(q)),final(q).bits@.value()==255,len(final(q).bytes@)==0,
        forall|k:int|0<=k<7 ==> #[trigger] final(q).cells@[k].value().is_none(),
        out.len()==len(old(q).bytes@),
        forall|i:int|0<=i<out.len() ==> #[trigger] out@[i]==original_inline(old(q),i),
{
    let _=close_inline(&mut *q);
    let b=snapshot(q.fifo.load(Tracked(q.word.borrow())));
    proof {
        injective(b,q.bytes@);
        projection(b);
        projection(old(q).bytes@);
        assert(ids(b) =~= ids(old(q).bytes@).skip(0));
    }
    let n=(b[7]-8) as usize;
    let mut values=Vec::<T>::new();
    while values.len()<n
        invariant
            sealed_inline(q),n==len(old(q).bytes@),values.len()+len(q.bytes@)==n,
            ids(old(q).bytes@).len()==n,
            ids(q.bytes@)==ids(old(q).bytes@).skip(values.len() as int),
            forall|k:int|0<=k<7 && #[trigger] q.cells@[k].value().is_some() ==>
                q.cells@[k].value()==old(q).cells@[k].value(),
            forall|i:int|0<=i<values.len() ==> #[trigger] values@[i]==original_inline(old(q),i),
        decreases n-values.len(),
    {
        let ghost before=q.bytes@;
        let ghost cells=q.cells@;
        let ghost prior=values@;
        let ghost i=values.len() as int;
        proof {
            projection(before);
            vstd::seq_lib::lemma_seq_skip_index(ids(old(q).bytes@),i,0);
            let head=ids(before)[0];
            assert(ids(before).to_set().contains(head));
            assert(head<7);
            assert(q.phases@[head]==Phase::Published);
            assert(matches_slot(q,head));
            assert(cells[head as int].value().is_some());
            assert(cells[head as int].value()==Some(original_inline(old(q),i)));
        }
        let (id,item)=extract(&mut *q,false,false).unwrap();
        values.push(item);
        proof {
            head_tail(before,q.bytes@,id);
            assert(id==ids(before)[0]);
            assert(item==original_inline(old(q),i));
            assert forall|k:int|0<=k<7 && #[trigger] q.cells@[k].value().is_some() implies
                q.cells@[k].value()==old(q).cells@[k].value() by {
                assert(k!=id);
                assert(cells[k].value().is_some());
            }
            assert forall|j:int|0<=j<values.len() implies #[trigger] values@[j]==original_inline(old(q),j) by {
                if j<i {assert(prior[j]==original_inline(old(q),j));} else {assert(j==i);}
            }
            ids(old(q).bytes@).lemma_seq_skip_skip(i);
            assert(ids(before).skip(1) =~= ids(q.bytes@));
            assert(ids(q.bytes@) =~= ids(old(q).bytes@).skip(values.len() as int));
        }
    }
    proof {
        projection(q.bytes@);
        assert(ids(q.bytes@) =~= Seq::<u8>::empty());
        let m=q.bits@.value();
        assert forall|k:u8|k<7 implies #[trigger] free_bit(m&127,k) by {
            assert(matches_slot(q,k));
            assert(!ids(q.bytes@).to_set().contains(k));
            assert(q.phases@[k]!=Phase::Published);
            assert(q.phases@[k]==Phase::Free);
        }
        free_mask(m);
        assert forall|i:int|0<=i<7 implies #[trigger] q.cells@[i].value().is_none() by {
            assert(matches_slot(q,i as u8));
            assert(free_bit(m&127,i as u8));
            assert(q.phases@[i as u8]==Phase::Free);
        }
    }
    values
}
}

verus! {
// The last producer keeps the exact rejected value or extends the
// drain by one. The previous occupants can have repeated equal values.
fn last_offer<T>(q:&mut Inline<T>,value:T,local:bool)->(out:(Option<T>,Vec<T>))
    requires ready(old(q)) || sealed_inline(old(q)),
    ensures sealed_inline(final(q)),final(q).bits@.value()==255,len(final(q).bytes@)==0,
        forall|k:int|0<=k<7 ==> #[trigger] final(q).cells@[k].value().is_none(),
        forall|i:int|0<=i<len(old(q).bytes@) ==> #[trigger] out.1@[i]==original_inline(old(q),i),
        if !closed(old(q).bytes@) && 0<old(q).bits@.value()<128 {
            out.0.is_none() && out.1.len()==len(old(q).bytes@)+1
                && out.1@[len(old(q).bytes@) as int]==value
        } else {
            out.0==Some(value) && out.1.len()==len(old(q).bytes@)
        },
{
    let offered=insert(&mut *q,value,local);
    let ghost before=old(q).bytes@;
    let ghost after=q.bytes@;
    let ghost n=len(before) as int;
    proof {
        projection(before);
        projection(after);
    }
    let rejected=match offered {
        Ok(id)=>{
            proof {
                assert(len(after)==n+1);
                assert(contents(before).len()==n);
                assert(contents(after)[n]==if local {(id+128) as u8} else {id});
                assert(ids(after)[n]==raw_id(contents(after)[n]));
                assert(ids(after)[n]==id);
                assert(original_inline(q,n)==value);
                assert forall|i:int|0<=i<n implies #[trigger] original_inline(q,i)==original_inline(old(q),i) by {
                    assert(contents(after)[i]==contents(before)[i]);
                    assert(ids(after)[i]==ids(before)[i]);
                    let k=ids(before)[i];
                    assert(ids(before).to_set().contains(k));
                    assert(k<7);
                    assert(old(q).phases@[k]==Phase::Published);
                    assert(matches_slot(old(q),k));
                    assert(k!=id);
                    assert(q.cells@[k as int].value()==old(q).cells@[k as int].value());
                }
            }
            None
        },
        Err(v)=>{
            proof {
                assert forall|i:int|0<=i<n implies #[trigger] original_inline(q,i)==original_inline(old(q),i) by {
                    let k=ids(before)[i];
                    assert(ids(before).to_set().contains(k));
                    assert(k<7);
                    assert(q.cells@[k as int].value()==old(q).cells@[k as int].value());
                }
            }
            Some(v)
        }
    };
    proof {if offered.is_err() {assert(rejected==Some(value));}}
    let ghost queued=*q;
    let items=drain_inline(&mut *q);
    proof {
        assert forall|i:int|0<=i<n implies #[trigger] items@[i]==original_inline(old(q),i) by {
            assert(items@[i]==original_inline(&queued,i));
        }
        if items.len()>n {
            assert(items@[n]==original_inline(&queued,n));
        }
    }
    (rejected,items)
}
}

verus! {
fn retry_saturated<T>(q:&mut Inline<T>,value:T,local:bool)->(out:(u8,T))
    requires ready(old(q)),old(q).bits@.value()==0,len(old(q).bytes@)==7,!closed(old(q).bytes@),
    ensures ready(final(q)),final(q).bits@.value()==0,len(final(q).bytes@)==7,
        out.0<7,out.0==ids(old(q).bytes@)[0],out.1==original_inline(old(q),0),
        final(q).cells@[out.0 as int].value()==Some(value),
        contents(final(q).bytes@)==contents(old(q).bytes@).remove(0).push(
            if local {(out.0+128) as u8} else {out.0}),
        forall|k:int|0<=k<7 && k!=out.0 ==>
            #[trigger] final(q).cells@[k].value()==old(q).cells@[k].value(),
{
    let returned=insert(&mut *q,value,local).unwrap_err();
    let ghost unchanged=q.cells@;
    let (id,prior)=extract(&mut *q,false,false).unwrap();
    proof {
        projection(old(q).bytes@);
        assert(contents(old(q).bytes@)[0]==old(q).bytes@[0]);
        assert(id==ids(old(q).bytes@)[0]);
        assert(unchanged[id as int].value()==old(q).cells@[id as int].value());
        assert(prior==original_inline(old(q),0));
        sole_return(id);
        assert((0u8|(1u8<<id))==(1u8<<id)) by(bit_vector);
        assert(q.bits@.value()==1u8<<id);
        assert forall|k:int|0<=k<7 && k!=id implies
            #[trigger] q.cells@[k].value()==old(q).cells@[k].value() by {
            assert(unchanged[k].value()==old(q).cells@[k].value());
        }
    }
    let ghost pending=q.cells@;
    let Ok(selected)=insert(&mut *q,returned,local) else {assert(false);unreachable!()};
    assert(selected==id);
    assert forall|k:int|0<=k<7 && k!=id implies
        #[trigger] q.cells@[k].value()==old(q).cells@[k].value() by {
        assert(pending[k].value()==old(q).cells@[k].value());
    }
    (id,prior)
}
}

include!("support/transport_api.rs");
