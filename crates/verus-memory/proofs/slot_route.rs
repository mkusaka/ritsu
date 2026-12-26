// The identity predicates used by the iRC11 transport proof coincide
// with the SC ledger, even for pinned tickets or a closed queue.
include!("index_atomic.rs");
include!("support/slot_route.rs");
verus! {
proof fn length_field(b:[u8;8])
    requires valid(b),
    ensures ((encoded(b)>>56u64)&7u64)==len(b),
{
    let w=encoded(b);
    word_roundtrip(w,b);
    header(w);
    let count=b[7];
    assert(((w>>56u64)&7u64)==if count>=8 {sub(count,8u8) as u64} else {count as u64})
        by(bit_vector) requires w>>56u64==count as u64,count<16;
}

proof fn ticket_lane(b:[u8;8],k:u64)
    requires valid(b),k<len(b),
    ensures ((encoded(b)>>((k*8) as u64))&127u64)==ids(b)[k as int] as u64,
{
    let w=encoded(b);
    word_roundtrip(w,b);
    unpack(w,k);
    projection(b);
    let x=b[k as int];
    assert(x==lane(w,k));
    let sh=(k*8) as u64;
    assert(((w>>sh)&127u64)==if x>=128 {sub(x,128u8) as u64} else {x as u64})
        by(bit_vector) requires x==((w>>sh)&255u64) as u8;
    assert(ids(b)[k as int]==raw_id(x));
}

proof fn route(bits:u8,b:[u8;8],slots:Map<u8,Phase>,id:u8)
    requires live_word(bits,b,slots),id<7,
    ensures ticket(id)(encoded(b))==(slots[id]==Phase::Published),
        bit(id)(bits)==(slots[id]==Phase::Free),
{
    length_field(b);
    projection(b);
    let word=encoded(b);
    assert(free_bit(bits,id)==(slots[id]==Phase::Free));
    assert(ids(b).to_set().contains(id)==(slots[id]==Phase::Published));
    if ticket(id)(word) {
        let k=choose|k:u64|#[trigger] lane_matches(word,k,id);
        ticket_lane(b,k);
        assert(ids(b).contains(id));
    }
    if ids(b).contains(id) {
        let k=ids(b).index_of(id) as u64;
        ticket_lane(b,k);
        assert((word>>((k*8) as u64))&127u64==id as u64);
        assert(lane_matches(word,k,id));
        assert(ticket(id)(word));
    }
}
}
