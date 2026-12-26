// Both transports recover one destructor input per occupied ticket.
verus! {
spec fn paired<T>(values:Seq<Option<T>>,w:u64,k:u64,id:u8)->bool {
    &&& id<7 && lane_matches(w,k,id) && values[id as int].is_some()
    &&& forall|j:u64| #[trigger] lane_matches(w,j,id) ==> j==k
    &&& forall|x:u8| #[trigger] lane_matches(w,k,x) ==> x==id
}
spec fn covered_lane<T>(values:Seq<Option<T>>,w:u64,k:u64)->bool {
    exists|id:u8| #[trigger] paired(values,w,k,id)
}
proof fn bijection<T>(bits:u8,bytes:[u8;8],phases:Map<u8,Phase>,values:Seq<Option<T>>,w:u64)
    requires packed::repr(bits,bytes,phases),w==spec_u64_from_le_bytes(bytes@),values.len()==7,
        forall|i:u8|i<7 ==> (#[trigger] values[i as int]).is_some()==ticket(i)(w),
    ensures forall|k:u64|k<((w>>56u64)&7u64) ==> #[trigger] covered_lane(values,w,k),
        forall|i:u8|i<7 && (#[trigger] values[i as int]).is_some() ==> exists|k:u64| #[trigger] paired(values,w,k,i),
{
    assert forall|k:u64|k<((w>>56u64)&7u64) implies #[trigger] covered_lane(values,w,k) by {
        let id=packed::position(bits,bytes,phases,k);
        assert(ticket(id)(w));
        assert(values[id as int].is_some());
        assert forall|x:u8| #[trigger] lane_matches(w,k,x) implies x==id by {}
        assert(paired(values,w,k,id));
    }
    assert forall|i:u8|i<7 && (#[trigger] values[i as int]).is_some() implies exists|k:u64| #[trigger] paired(values,w,k,i) by {
        assert(ticket(i)(w));
        let k=choose|k:u64| #[trigger] lane_matches(w,k,i);
        let id=packed::position(bits,bytes,phases,k);
        assert(i==id);
        assert forall|x:u8| #[trigger] lane_matches(w,k,x) implies x==id by {}
        assert(paired(values,w,k,i));
    }
}
}
