// A closed transport has no new successful reservations after the
// capacity seal. Project away that high bit and apply the common rank.
include!("inline_overlap.rs");
include!("support/slot_progress.rs");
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

proof fn free_mask(mask:u8)
    requires mask>=128,forall|k:u8|k<7 ==> #[trigger] free_bit(mask&127,k),
    ensures mask==255,
{
    assert(free_bit(mask&127,0));
    assert(free_bit(mask&127,1));
    assert(free_bit(mask&127,2));
    assert(free_bit(mask&127,3));
    assert(free_bit(mask&127,4));
    assert(free_bit(mask&127,5));
    assert(free_bit(mask&127,6));
    let low=mask&127;
    assert(mask==255u8) by(bit_vector)
        requires mask>=128u8,low==mask&127u8,low & (1u8<<0u8) != 0u8,low & (1u8<<1u8) != 0u8,low & (1u8<<2u8) != 0u8,
            low & (1u8<<3u8) != 0u8,low & (1u8<<4u8) != 0u8,low & (1u8<<5u8) != 0u8,low & (1u8<<6u8) != 0u8;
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
