// No escaped lease remains at exclusive destruction. Both atomic
// frontiers and all seven state and payload permissions are consumed.
include!("inline_destroy.rs");
include!("../proofs/support/terminal_slots.rs");
verus! {
fn dispose<T>(q:Inline<T>,Tracked(s):Tracked<State<T>>)->(out:(u8,u64,Vec<Option<T>>))
    requires coherent(&q,&s),forall|i:u8|i<7 ==> #[trigger] s.table.ledger.central@.dom().contains(i),
    ensures out.0==s.bits,out.1==spec_u64_from_le_bytes(s.bytes@),out.2.len()==7,
        forall|i:u8|i<7 ==> #[trigger] out.2@[i as int]==*s.table.seats[i].data.value(),
        forall|i:u8|i<7 ==> (#[trigger] out.2@[i as int]).is_some()==ticket(i)(out.1)
            && out.2@[i as int].is_none()==bit(i)(out.0),
        forall|k:u64|k<((out.1>>56u64)&7u64) ==> #[trigger] covered_lane(out.2@,out.1,k),
        forall|i:u8|i<7 && (#[trigger] out.2@[i as int]).is_some()
            ==> exists|k:u64| #[trigger] paired(out.2@,out.1,k,i),
{
    let (mask,_,Ghost(m))=q.mask.into_inner(Tracked(s.mask.p));
    let (fifo,_,Ghost(f))=q.fifo.into_inner(Tracked(s.fifo.p));
    proof {
        terminal_value(&s.mask,s.bits,m);
        terminal_value(&s.fifo,spec_u64_from_le_bytes(s.bytes@),f);
        assert forall|i:u8|i<q.slots.len() implies #[trigger] attached(q.slots@,s.table.seats,i) by {
            assert(matches(q.slots@,&s.table,i));
        }
    }
    let ghost cells=q.slots@;
    let values=into_values(q.slots,Tracked(s.table.seats));
    assert forall|i:u8|i<7 implies (#[trigger] values@[i as int]).is_some()==ticket(i)(fifo)
        && values@[i as int].is_none()==bit(i)(mask) by {
        assert(s.table.ledger.central@.dom().contains(i));
        assert(matches(cells,&s.table,i));
        assert(values@[i as int]==*s.table.seats[i].data.value());
        packed::lookup(mask&127,s.bytes,s.table.ledger.auth@,i);
        assert((mask&(1u8<<i))==((mask&127u8)&(1u8<<i))) by(bit_vector) requires i<7;
    }
    proof {bijection(mask&127,s.bytes,s.table.ledger.auth@,values@,fifo);}
    (mask,fifo,values)
}
}
