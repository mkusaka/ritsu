// From the second seal onward no new reservation can win. Owner shifts,
// private rollback, placement, pointer removal and mask OR are the only
// remaining productive cuts. Progress still requires service for each.
include!("box_reject.rs");
include!("../proofs/support/slot_progress.rs");
verus! {
spec fn closing<T>(s:Machine<T>)->bool {
    live(&s) && s.bits>=128 && s.word[7]>=8
}
spec fn empty<T>(s:Machine<T>)->bool {
    &&& s.bits==255 && s.word[7]==8
    &&& forall|i:u8|i<7 ==> #[trigger] s.b.ledger.central@.dom().contains(i)
    &&& forall|i:u8|#[trigger] s.b.cells.dom().contains(i) ==>
        s.b.cells[i].value.is_none() && s.b.cells[i].last.next==ptr_null_mut::<T>()
}
proof fn terminal<T>(s:Machine<T>)
    requires closing(s),debt(s.b.ledger.auth@)==0,
    ensures empty(s),
{
    let m=s.b.ledger.auth@;
    bounds(m);
    packed::drained(s.bits,s.word,m);
    assert forall|i:u8|i<7 implies #[trigger] s.b.ledger.central@.dom().contains(i) by {
        assert(m[i]==Phase::Free);
    }
    assert forall|i:u8|#[trigger] s.b.cells.dom().contains(i) implies
        s.b.cells[i].value.is_none() && s.b.cells[i].last.next==ptr_null_mut::<T>() by {
        assert(aligned(&s.b.ledger,s.b.cells,s.b.layout,i));
        assert(m[i]==Phase::Free);
    }
}

// Account for one transition without the facts about all the others. The
// action at i mentions the state at i+1, which would lead to the next action.
proof fn closing_step<T>(r:Run,s:Machine<T>,i:nat)
    requires closing(s),s.b.ledger.auth@==(r.states)(i),
        closing_action((r.states)(i),(r.states)(i+1),(r.dispatch)(i)),
    ensures step(r,i),
        (r.dispatch)(i).is_some() ==> at(r,i+1)+1==at(r,i),
{
    let a=(r.states)(i);
    let b=(r.states)(i+1);
    if let Some(k)=(r.dispatch)(i) {
        account(a,k,b[k]);
        assert(units(a[k])==units(b[k])+1);
    }
}

proof fn completed<T>(r:Run,s:spec_fn(nat)->Machine<T>)->(end:nat)
    requires forall|i:nat| #[trigger] closing(s(i)) && s(i).b.ledger.auth@==(r.states)(i),
        forall|i:nat| #[trigger] closing_action((r.states)(i),(r.states)(i+1),(r.dispatch)(i)),
        forall|i:nat| #[trigger] fair(r,i),
    ensures forall|i:nat|i>=end ==> #[trigger] empty(s(i)),
{
    hide(closing);
    hide(closing_action);
    hide(step);
    hide(empty);
    assert forall|i:nat| #[trigger] step(r,i) by {
        assert(closing(s(i)));
        assert(closing_action((r.states)(i),(r.states)(i+1),(r.dispatch)(i)));
        closing_step(r,s(i),i);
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

verus! {
proof fn persistent<T>(r:Run,s:spec_fn(nat)->Machine<T>,i:nat)
    requires closing(s(0)),forall|j:nat| #[trigger] follows(s(j),s(j+1),(r.dispatch)(j)),
    ensures closing(s(i)),s(i).b.layout==s(0).b.layout,
    decreases i,
{
    if i>0 {
        persistent(r,s,(i-1) as nat);
        let j=(i-1) as nat;
        assert(follows(s(j),s(j+1),(r.dispatch)(j)));
    }
}

spec fn complete_state<T>(s:spec_fn(nat)->Machine<T>,i:nat)->bool {
    empty(s(i)) && s(i).b.layout==s(0).b.layout
        && frontier(s(i).mask.p,s(i).mask.base,s(i).mask.last,255)
        && frontier(s(i).fifo.p,s(i).fifo.base,s(i).fifo.last,spec_u64_from_le_bytes(s(i).word@))
}

proof fn eventually_empty<T>(r:Run,s:spec_fn(nat)->Machine<T>)->(end:nat)
    requires closing(s(0)),forall|i:nat| #[trigger] follows(s(i),s(i+1),(r.dispatch)(i)),
        forall|i:nat| #[trigger] (r.states)(i)==s(i).b.ledger.auth@,
        forall|i:nat| #[trigger] fair(r,i),
    ensures forall|i:nat|i>=end ==> #[trigger] complete_state(s,i),
{
    assert forall|i:nat| #[trigger] closing(s(i)) && s(i).b.ledger.auth@==(r.states)(i) by {
        persistent(r,s,i);
    }
    assert forall|i:nat| #[trigger] closing_action((r.states)(i),(r.states)(i+1),(r.dispatch)(i)) by {
        assert(closing(s(i)));
        assert(follows(s(i),s(i+1),(r.dispatch)(i)));
    }
    let end=completed(r,s);
    assert forall|i:nat|i>=end implies #[trigger] complete_state(s,i) by {
        persistent(r,s,i);
        assert(empty(s(i)));
    }
    end
}
}
