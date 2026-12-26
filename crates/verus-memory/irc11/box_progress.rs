// From the second seal onward no new reservation can win. Owner shifts,
// private rollback, placement, pointer removal and mask OR are the only
// remaining productive cuts. Progress still requires service for each.
include!("box_hold.rs");
include!("../proofs/support/slot_progress.rs");
verus! {
struct Snapshot<T> {
    board:Board<T>,
    mask:u8,
    bytes:[u8;8],
}
spec fn closing<T>(s:Snapshot<T>)->bool {
    &&& ready(&s.board) && s.mask>=128 && s.bytes[7]>=8
    &&& packed::repr(s.mask&127,s.bytes,s.board.ledger.auth@)
}
spec fn empty<T>(s:Snapshot<T>)->bool {
    &&& s.mask==255 && s.bytes[7]==8
    &&& forall|i:u8|i<7 ==> #[trigger] s.board.ledger.central@.dom().contains(i)
    &&& forall|i:u8|#[trigger] s.board.cells.dom().contains(i) ==>
        s.board.cells[i].value.is_none() && s.board.cells[i].last.next==ptr_null_mut::<T>()
}
proof fn terminal<T>(s:Snapshot<T>)
    requires closing(s),debt(s.board.ledger.auth@)==0,
    ensures empty(s),
{
    let m=s.board.ledger.auth@;
    bounds(m);
    packed::drained(s.mask,s.bytes,m);
    assert forall|i:u8|i<7 implies #[trigger] s.board.ledger.central@.dom().contains(i) by {
        assert(m[i]==Phase::Free);
    }
    assert forall|i:u8|#[trigger] s.board.cells.dom().contains(i) implies
        s.board.cells[i].value.is_none() && s.board.cells[i].last.next==ptr_null_mut::<T>() by {
        assert(aligned(&s.board.ledger,s.board.cells,s.board.layout,i));
        assert(m[i]==Phase::Free);
    }
}

proof fn completed<T>(r:Run,s:spec_fn(nat)->Snapshot<T>)->(end:nat)
    requires forall|i:nat| #[trigger] closing(s(i)) && s(i).board.ledger.auth@==(r.states)(i),
        forall|i:nat| #[trigger] closing_action((r.states)(i),(r.states)(i+1),(r.dispatch)(i)),
        forall|i:nat| #[trigger] fair(r,i),
    ensures forall|i:nat|i>=end ==> #[trigger] empty(s(i)),
{
    assert forall|i:nat| #[trigger] step(r,i) by {
        assert(closing(s(i)));
        let a=(r.states)(i);
        let b=(r.states)(i+1);
        assert(closing_action(a,b,(r.dispatch)(i)));
        if let Some(k)=(r.dispatch)(i) {
            account(a,k,b[k]);
            assert(units(a[k])==units(b[k])+1);
        }
    }
    let end=finish(r,0);
    assert forall|i:nat|i>=end implies #[trigger] empty(s(i)) by {
        assert(closing(s(i)));
        assert(at(r,i)==0);
        terminal(s(i));
    }
    end
}
}
