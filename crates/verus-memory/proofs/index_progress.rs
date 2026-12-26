// Closed suffix after the *last* new reservation. A credit remains live
// until release, even after its ticket has left the queue.
include!("index_overlap.rs");
include!("support/slot_progress.rs");

verus! {
proof fn empty_pool<T>(q:&Pool<T>,r:&Rights<T>,l:&Ledger)
    requires shared(q,r,l),debt(r.slots)==0,
    ensures ready(q,r), len(r.bytes)==0, r.owned.dom()==Set::<u8>::empty(),
        forall|i:u8|i<7 ==> #[trigger] free_bit(r.bits.value(),i),
{
    empty_physical(q,r,l,r.bits.value());
}

proof fn empty_physical<T>(q:&Pool<T>,r:&Rights<T>,l:&Ledger,b:u8)
    requires shared_mask(q,r,l,b),debt(r.slots)==0,
    ensures destructible(q,r),len(r.bytes)==0,r.owned.dom()==Set::<u8>::empty(),
        b==127,forall|i:u8|i<7 ==> #[trigger] free_bit(b,i),
{
    bounds(r.slots);
    assert forall|i:u8|i<7 implies #[trigger] correct_cell(q,r,i) by {
        assert(bound(q,r,i));
        assert(r.slots[i]==Phase::Free);
    }
    assert(r.owned.dom() =~= Set::<u8>::empty()) by {
        assert forall|i:u8| !#[trigger] r.owned.dom().contains(i) by {
            if i<7 { assert(correct_cell(q,r,i)); }
        }
    }
    projection(r.bytes);
    if len(r.bytes)>0 {
        let id=ids(r.bytes)[0];
        assert(ids(r.bytes).to_set().contains(id));
        assert(r.slots[id]==Phase::Published);
    }
    assert forall|i:u8|i<7 implies #[trigger] free_bit(b,i) by {
        assert(r.slots[i]==Phase::Free);
    }
    all_free_bits(b);
}
}

verus! {
// The rank only counts productive steps. It gives no time bound on
// servicing a particular worker or scheduling it to run.
proof fn eventually_empty<T>(q:&Pool<T>,r:Run,
    rights:spec_fn(nat)->Rights<T>, ledgers:spec_fn(nat)->Ledger)
    ->(end:nat)
    requires scheduled(r),
        forall|i:nat| #[trigger] shared(q,&rights(i),&ledgers(i))
            && rights(i).slots==(r.states)(i) && closed(rights(i).bytes),
    ensures forall|i:nat|i>=end ==> #[trigger] ready(q,&rights(i))
        && len(rights(i).bytes)==0 && rights(i).owned.dom()==Set::<u8>::empty()
        && (forall|k:u8|k<7 ==> #[trigger] free_bit(rights(i).bits.value(),k)),
{
    let end=finish(r,0);
    assert forall|i:nat|i>=end implies #[trigger] ready(q,&rights(i))
        && len(rights(i).bytes)==0 && rights(i).owned.dom()==Set::<u8>::empty()
        && (forall|k:u8|k<7 ==> #[trigger] free_bit(rights(i).bits.value(),k)) by {
        assert(shared(q,&rights(i),&ledgers(i)));
        assert(at(r,i)==0);
        empty_pool(q,&rights(i),&ledgers(i));
    }
    end
}
}

verus! {
spec fn sealed_empty<T>(q:&Pool<T>,r:&Rights<T>)->bool {
    &&& destructible(q,r)
    &&& closed(r.bytes) && len(r.bytes)==0 && r.bits.value()==255
    &&& r.owned.dom()==Set::<u8>::empty()
    &&& forall|i:u8| i<7 ==> #[trigger] r.cells[i].value()==core::ptr::null_mut::<T>()
}

// A sealed suffix can return every low credit without ever reopening
// admission. The physical state then admits exclusive destruction.
proof fn eventually_sealed_empty<T>(q:&Pool<T>,r:Run,
    rights:spec_fn(nat)->Rights<T>,ledgers:spec_fn(nat)->Ledger)
    ->(end:nat)
    requires scheduled(r),
        forall|i:nat| #[trigger] sealed_pool(q,&rights(i),&ledgers(i))
            && rights(i).slots==(r.states)(i),
    ensures forall|j:nat|j>=end ==> #[trigger] sealed_empty(q,&rights(j)),
{
    let end=finish(r,0);
    assert forall|j:nat|j>=end implies #[trigger] sealed_empty(q,&rights(j)) by {
        assert(sealed_pool(q,&rights(j),&ledgers(j)));
        assert(at(r,j)==0);
        let m=rights(j).bits.value();
        empty_physical(q,&rights(j),&ledgers(j),low(m));
        assert(m==255u8) by(bit_vector) requires m>=128u8,m&127u8==127u8;
        assert forall|i:u8| i<7 implies #[trigger] rights(j).cells[i].value()==core::ptr::null_mut::<T>() by {
            assert(correct_cell(q,&rights(j),i));
        }
    }
    end
}
}

verus! {
// No outstanding leases at entry. The owner can clear the complete
// sealed backlog in FIFO order without relying on dispatch fairness.
fn sealed_drain<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,Tracked(l):Tracked<&mut Ledger>)
    ->(out:Vec<T>)
    requires sealed_pool(q,old(r),old(l)),destructible(q,old(r)),
    ensures sealed_pool(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        sealed_empty(q,final(r)),debt(final(r).slots)==0,
        out.len()==len(old(r).bytes),
        forall|i:int| 0<=i<out.len() ==> #[trigger] out@[i]==original(old(r),i),
{
    let b=snapshot(q.fifo.load(Tracked(&r.word)));
    proof {
        injective(b,r.bytes);
        projection(b);
        assert forall|k:u8| k<7 implies #[trigger] pooled(r.slots[k]) by {
            assert(correct_cell(q,r,k));
        }
        assert(ids(b) =~= ids(b).skip(0));
    }
    let n=(b[7]-8) as usize;
    let mut results=Vec::<T>::new();
    while results.len()<n
        invariant
            sealed_pool(q,r,l),l.auth.id()==old(l).auth.id(),
            n==len(old(r).bytes),results.len()+len(r.bytes)==n,
            ids(old(r).bytes).len()==n,
            ids(r.bytes)==ids(old(r).bytes).skip(results.len() as int),
            forall|k:u8| k<7 ==> #[trigger] pooled(r.slots[k]),
            forall|i:int| 0<=i<results.len() ==> #[trigger] results@[i]==original(old(r),i),
            forall|k:u8| #[trigger] r.owned.dom().contains(k) ==>
                old(r).owned.dom().contains(k) && r.owned[k]==old(r).owned[k],
        decreases n-results.len(),
    {
        let ghost before=r.bytes;
        let ghost phases=r.slots;
        let ghost values=r.owned;
        let ghost earlier=results@;
        let ghost i=results.len() as int;
        proof {
            projection(before);
            vstd::seq_lib::lemma_seq_skip_index(ids(old(r).bytes),i,0);
            let id=ids(before)[0];
            assert(ids(before).to_set().contains(id));
            assert(id<7);
            assert(r.slots[id]==Phase::Published);
            assert(bound(q,r,id));
            assert(r.owned.dom().contains(id));
            assert(original(r,0)==original(old(r),i));
        }
        let item=sealed_pop(q,Tracked(&mut *r),Tracked(&mut *l));
        results.push(item);
        proof {
            assert forall|k:u8| k<7 implies #[trigger] pooled(r.slots[k]) by {
                assert(pooled(phases[k]));
            }
            assert forall|k:u8| #[trigger] r.owned.dom().contains(k) implies
                old(r).owned.dom().contains(k) && r.owned[k]==old(r).owned[k] by {
                assert(values.dom().contains(k));
            }
            assert forall|j:int| 0<=j<results.len() implies #[trigger] results@[j]==original(old(r),j) by {
                if j<i { assert(earlier[j]==original(old(r),j)); }
                else { assert(j==i); }
            }
            ids(old(r).bytes).lemma_seq_skip_skip(i);
            assert(ids(before).skip(1) =~= ids(r.bytes));
            assert(ids(r.bytes) =~= ids(old(r).bytes).skip(results.len() as int));
        }
    }
    proof {
        projection(r.bytes);
        assert(len(r.bytes)==0);
        assert(ids(r.bytes) =~= Seq::<u8>::empty());
        assert forall|k:u8| k<7 implies #[trigger] r.slots[k]==Phase::Free by {
            assert(pooled(r.slots[k]));
            assert(!ids(r.bytes).to_set().contains(k));
            assert(r.slots[k]!=Phase::Published);
        }
        bounds(r.slots);
        let m=r.bits.value();
        empty_physical(q,r,l,low(m));
        assert(m==255u8) by(bit_vector) requires m>=128u8,m&127u8==127u8;
        assert forall|i:u8| i<7 implies #[trigger] r.cells[i].value()==core::ptr::null_mut::<T>() by {
            assert(correct_cell(q,r,i));
        }
    }
    results
}
}

verus! {
// Project both physical close updates into the ledger before owner
// service. A caller finding the FIFO closed must still seal the mask.
fn close_and_drain<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>)
    ->(out:(bool,Vec<T>))
    requires ready(q,old(r)),
    ensures sealed_empty(q,final(r)),debt(final(r).slots)==0,
        out.0==!closed(old(r).bytes),out.1.len()==len(old(r).bytes),
        forall|i:int| 0<=i<out.1.len() ==> #[trigger] out.1@[i]==original(old(r),i),
{
    let tracked mut ledger=share(q,r);
    proof {projection_mask(r.bits.value(),0);}
    let first=close_both(&q.fifo,&q.mask,Tracked(&mut r.word),Tracked(&mut r.bits),
        Ghost(old(r).bytes),Ghost(old(r).slots));
    proof {
        r.bytes=choose|after:[u8;8]| #[trigger] encoded(after)==r.word.value() && closed(after)
            && live_word(low(r.bits.value()),after,old(r).slots) && ids(old(r).bytes)==ids(after);
        projection(old(r).bytes);
        projection(r.bytes);
        assert forall|k:u8| k<7 implies #[trigger] bound(q,r,k) by {
            assert(correct_cell(q,old(r),k));
        }
        assert forall|k:u8| k<7 implies #[trigger] correct_cell(q,r,k) by {
            assert(correct_cell(q,old(r),k));
        }
        assert(sealed_pool(q,r,&ledger));
        assert(destructible(q,r));
    }
    let ghost order=ids(r.bytes);
    let ghost payloads=r.owned;
    let values=sealed_drain(q,Tracked(&mut *r),Tracked(&mut ledger));
    assert forall|i:int| 0<=i<values.len() implies #[trigger] values@[i]==original(old(r),i) by {
        assert(values@[i]==payloads[order[i]].body.value());
    }
    (first,values)
}
}
