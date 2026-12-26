// A claimed cell still contains the old FULL tag. Use the winning
// removal as its lower bound until the consumer writes EMPTY.
include!("history_room.rs");
verus! {
spec fn floor<T>(s:&State<T>,id:u8)->ThreadView {
    if s.table.ledger.auth@[id]==Phase::Claimed && s.claims.dom().contains(id) {
        s.claims[id]
    } else {s.table.seats[id].view}
}
spec fn capacity<T>(s:&State<T>)->bool {
    forall|i:u8|i<7 && s.table.ledger.auth@[i]!=Phase::Published ==>
        #[trigger] room(&s.fifo,Some(floor(s,i)))
}
spec fn framed<T>(a:&State<T>,b:&State<T>,id:u8)->bool {
    &&& a.table==b.table || unchanged(&a.table,&b.table,id)
    &&& a.claims==b.claims || b.claims==a.claims.insert(id,b.claims[id])
}
proof fn retain_room<T>(a:&State<T>,b:&State<T>,id:u8)
    requires capacity(a),framed(a,b,id),a.fifo.p.loc()==b.fifo.p.loc(),
        frontier(b.fifo.p,b.fifo.base,b.fifo.last,spec_u64_from_le_bytes(b.bytes@)),
        packed::repr(b.bits&127,b.bytes,b.table.ledger.auth@),
        a.fifo==b.fifo || (prior(a.fifo.p,b.fifo.p,b.fifo.last) &&
            b.fifo.base==a.fifo.base && b.fifo.last==a.fifo.last+1),
        id<7 && b.table.ledger.auth@[id]!=Phase::Published ==>
            room(&b.fifo,Some(floor(b,id))) ||
            (a.table.ledger.auth@[id]!=Phase::Published && floor(b,id).contains(floor(a,id))),
    ensures capacity(b),
{
    assert forall|i:u8|i<7 && b.table.ledger.auth@[i]!=Phase::Published implies
        #[trigger] room(&b.fifo,Some(floor(b,i))) by {
        if i!=id || !room(&b.fifo,Some(floor(b,i))) {
            if i!=id {
                assert(a.table.seats[i]==b.table.seats[i]);
                assert(a.table.ledger.auth@[i]==b.table.ledger.auth@[i]);
                assert(floor(a,i)==floor(b,i));
                ThreadView::contains_refl(floor(a,i));
            }
            assert(room(&a.fifo,Some(floor(a,i))));
            packed::spare(b.bits&127,b.bytes,b.table.ledger.auth@,i);
            keep_room(&a.fifo,&b.fifo,Some(floor(a,i)),Some(floor(b,i)));
        }
    }
}
}
