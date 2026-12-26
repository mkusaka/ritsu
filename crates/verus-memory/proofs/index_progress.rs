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
    bounds(r.slots);
    assert forall|i:u8|i<7 implies #[trigger] l.central@.dom().contains(i) by {
        assert(r.slots[i]==Phase::Free);
    }
    quiescent(q,r,l);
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
    assert forall|i:u8|i<7 implies #[trigger] free_bit(r.bits.value(),i) by {
        assert(r.slots[i]==Phase::Free);
    }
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
