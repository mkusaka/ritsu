// No FIFO duplicate can refer to a single destructor input twice,
// even when payloads are equal or have identical ZST addresses.
include!("box_final.rs");
verus! {
spec fn paired<T>(values:Seq<Option<T>>,w:u64,k:u64,id:u8)->bool {
    &&& id<7 && lane_matches(w,k,id) && values[id as int].is_some()
    &&& forall|j:u64| #[trigger] lane_matches(w,j,id) ==> j==k
    &&& forall|x:u8| #[trigger] lane_matches(w,k,x) ==> x==id
}
spec fn covered_lane<T>(values:Seq<Option<T>>,w:u64,k:u64)->bool {
    exists|id:u8| #[trigger] paired(values,w,k,id)
}
proof fn bijection<T>(s:&Machine<T>,values:Seq<Option<T>>,w:u64)
    requires live(s),w==spec_u64_from_le_bytes(s.word@),values.len()==7,
        forall|i:u8|i<7 ==> (#[trigger] values[i as int]).is_some()==ticket(i)(w),
    ensures forall|k:u64|k<((w>>56u64)&7u64) ==> #[trigger] covered_lane(values,w,k),
        forall|i:u8|i<7 && (#[trigger] values[i as int]).is_some() ==> exists|k:u64| #[trigger] paired(values,w,k,i),
{
    assert forall|k:u64|k<((w>>56u64)&7u64) implies #[trigger] covered_lane(values,w,k) by {
        let id=packed::position(s.bits&127,s.word,s.b.ledger.auth@,k);
        assert(ticket(id)(w));
        assert(values[id as int].is_some());
        assert forall|x:u8| #[trigger] lane_matches(w,k,x) implies x==id by {}
        assert(paired(values,w,k,id));
    }
    assert forall|i:u8|i<7 && (#[trigger] values[i as int]).is_some() implies exists|k:u64| #[trigger] paired(values,w,k,i) by {
        assert(ticket(i)(w));
        let k=choose|k:u64| #[trigger] lane_matches(w,k,i);
        let id=packed::position(s.bits&127,s.word,s.b.ledger.auth@,k);
        assert(i==id);
        assert forall|x:u8| #[trigger] lane_matches(w,k,x) implies x==id by {}
        assert(paired(values,w,k,i));
    }
}
}
