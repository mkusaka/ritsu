// At shutdown a published slot may be claimed, but no new publication
// can replace it. Track the entire cell, including its allocation proof.
include!("box_settle.rs");
verus! {
proof fn keep_slot<T>(a:Machine<T>,b:Machine<T>,k:Option<u8>,id:u8)
    requires closing(a),follows(a,b,k),id<7,b.b.ledger.auth@[id]==Phase::Published,
    ensures k!=Some(id),a.b.ledger.auth@[id]==Phase::Published,
        a.b.cells.dom().contains(id),b.b.cells.dom().contains(id),
        a.b.cells[id]==b.b.cells[id],expected(&a.b,id)==expected(&b.b,id),
{
    assert(closing_action(a.b.ledger.auth@,b.b.ledger.auth@,k));
    if let Some(i)=k {
        assert(i!=id);
        if a.b.cells!=b.b.cells {assert(stays(&a.b,&b.b,id));}
    }
    assert(aligned(&a.b.ledger,a.b.cells,a.b.layout,id));
    assert(aligned(&b.b.ledger,b.b.cells,b.b.layout,id));
}
proof fn original<T>(r:Run,s:spec_fn(nat)->Machine<T>,i:nat,id:u8)
    requires closing(s(0)),forall|j:nat| #[trigger] follows(s(j),s(j+1),(r.dispatch)(j)),
        id<7,closing(s(i)),s(i).b.ledger.auth@[id]==Phase::Published,
    ensures s(0).b.ledger.auth@[id]==Phase::Published,
        s(0).b.cells.dom().contains(id),s(i).b.cells.dom().contains(id),
        s(i).b.cells[id]==s(0).b.cells[id],expected(&s(i).b,id)==expected(&s(0).b,id),
        forall|j:nat|j<i ==> #[trigger] (r.dispatch)(j)!=Some(id),
    decreases i,
{
    assert(aligned(&s(i).b.ledger,s(i).b.cells,s(i).b.layout,id));
    if i>0 {
        let h=(i-1) as nat;
        persistent(r,s,h);
        assert(follows(s(h),s(h+1),(r.dispatch)(h)));
        keep_slot(s(h),s(i),(r.dispatch)(h),id);
        original(r,s,h,id);
        assert forall|j:nat|j<i implies #[trigger] (r.dispatch)(j)!=Some(id) by {
            if j<h {assert((r.dispatch)(j)!=Some(id));}
            else {assert(j==h);}
        }
    }
}
}
