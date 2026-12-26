// Test quiescence against the live words without referring to lease
// ownership, then recover the central rights needed for destruction.
include!("box_bijection.rs");
verus! {
spec fn balanced(bits:u8,fifo:u64)->bool {
    forall|i:u8|i<7 ==> #[trigger] bit(i)(bits) || #[trigger] ticket(i)(fifo)
}
proof fn central<T>(s:&Machine<T>,i:u8)
    requires live(s),i<7,
    ensures bit(i)(s.bits)==(s.b.ledger.auth@[i]==Phase::Free),
        ticket(i)(spec_u64_from_le_bytes(s.word@))==(s.b.ledger.auth@[i]==Phase::Published),
        s.b.ledger.central@.dom().contains(i)==(bit(i)(s.bits) || ticket(i)(spec_u64_from_le_bytes(s.word@))),
{
    packed::lookup(s.bits&127,s.word,s.b.ledger.auth@,i);
    let bits=s.bits;
    assert((bits&(1u8<<i))==((bits&127u8)&(1u8<<i))) by(bit_vector) requires i<7;
    assert(s.b.ledger.central@.dom().contains(i)==pooled(s.b.ledger.auth@[i]));
}

spec fn final_events<T>(s:&Machine<T>,swaps:Map<u8,Rmw<*mut T>>)->bool {
    forall|i:u8|i<7 ==> #[trigger] swaps.dom().contains(i) && final_event(&s.b,i,swaps[i],boundary(s))
}
fn dispose_balanced<T>(q:Queue<T>,Tracked(s):Tracked<Machine<T>>,Tracked(p):Tracked<Pointers<T>>,
    Ghost(swaps):Ghost<Map<u8,Rmw<*mut T>>>)->(out:(u8,u64,Vec<Option<T>>,Tracked<ViewSeen>))
    requires live(&s),s.b.layout==layout(&q),mirrors(&q.slots,p,&s.b),
        balanced(s.bits,spec_u64_from_le_bytes(s.word@)),
        final_events(&s,swaps),
    ensures out.0==s.bits,out.1==spec_u64_from_le_bytes(s.word@),out.2.len()==7,
        out.3@@==boundary(&s),
        forall|k:u64|k<((out.1>>56u64)&7u64) ==> #[trigger] covered_lane(out.2@,out.1,k),
        forall|i:u8|i<7 && (#[trigger] out.2@[i as int]).is_some()
            ==> exists|k:u64| #[trigger] paired(out.2@,out.1,k,i),
        forall|i:int|0<=i<7 ==> #[trigger] out.2@[i]==expected(&s.b,i as u8),
        forall|i:u8|i<7 ==> ((#[trigger] out.2@[i as int]).is_some()==ticket(i)(out.1)
            && out.2@[i as int].is_none()==bit(i)(out.0)),
        forall|i:u8|i<7 && expected(&s.b,i).is_some() ==>
            (#[trigger] swaps[i]).end.contains(s.b.cells[i].value.unwrap().initialized),
{
    assert forall|i:u8|i<7 implies #[trigger] s.b.ledger.central@.dom().contains(i) by {
        central(&s,i);
        assert(bit(i)(s.bits) || ticket(i)(spec_u64_from_le_bytes(s.word@)));
    }
    let out=finish_owned(q,Tracked(s),Tracked(p),Ghost(swaps));
    assert forall|i:u8|i<7 implies ((#[trigger] out.2@[i as int]).is_some()==ticket(i)(out.1)
        && out.2@[i as int].is_none()==bit(i)(out.0)) by {
        central(&s,i);
        assert(s.b.ledger.central@.dom().contains(i));
        assert(out.2@[i as int].is_some()==(s.b.ledger.auth@[i]==Phase::Published));
    }
    proof {bijection(s.bits&127,s.word,s.b.ledger.auth@,out.2@,out.1);}
    out
}
}
