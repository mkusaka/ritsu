// Modification-order prefix may include arbitrary successful clones.
// Once borrowing and cloning stop, the service model indexes every
// remaining release by the owner's exact physical count.
include!("reclaim.rs");
include!("../proofs/support/retirement.rs");
verus! {
spec fn index(c:Seq<Cut>,r:Suffix,i:nat)->int {
    c.len()-(r.state)(i).live.len()
}
spec fn records(c:Seq<Cut>,r:Suffix,i:nat)->bool {
    let k=index(c,r,i);
    (r.action)(i) is Release ==> 0<=k<c.len() && decrement(c[k])
        && c[k].previous==(r.state)(i).live.len()
}
spec fn aligned(c:Seq<Cut>,r:Suffix)->bool {
    &&& chain(c,0,c.len()-1)
    &&& forall|i:nat| #[trigger] records(c,r,i)
}

// The terminal RMW is determined by credit exhaustion. No assumption
// identifies the last owner or requires a preselected terminal count.
proof fn final_cut(c:Seq<Cut>,r:Suffix)->(out:(nat,nat))
    requires service(r),!(r.state)(0).live.is_empty(),aligned(c,r),
    ensures out.0<out.1,(r.action)(out.0) is Release,
        (r.state)(out.0).loans.is_empty(),(r.state)(out.0).live.len()==1,
        c.last().previous==1,c.last().next==0,
        (r.action)(out.1)==Change::Finish,
        forall|i:nat|i>out.1 ==> #[trigger] (r.state)(i).freed,
        forall|j:int|0<=j<c.len() && decrement(#[trigger] c[j]) ==> c.last().end.contains(c[j].start),
{
    let (k,f)=terminal(r);
    assert(records(c,r,k));
    assert(index(c,r,k)==c.len()-1);
    let end=c.len()-1;
    assert forall|j:int|0<=j<c.len() && decrement(#[trigger] c[j])
        implies c.last().end.contains(c[j].start) by {
        if j<end { last_owner(c,j,end); } else {
            let x=c[end];
            ThreadView::contains_strict_contains(x.end,x.op.intermediate_thread_view);
            ThreadView::contains_trans(x.end,x.op.intermediate_thread_view,x.start);
        }
    }
    (k,f)
}

// Every loan outstanding at quiescence ends before its unique owner's
// release. That release carries all prior authorized reads to destruction.
proof fn loan(c:Seq<Cut>,r:Suffix,h:nat,b:nat,read:ThreadView,finish:ThreadView)->(out:(nat,nat,nat))
    requires service(r),aligned(c,r),(r.state)(0).loans.contains((h,b)),
        forall|i:nat| #[trigger] (r.action)(i)==Change::Release(h) ==>
            c[index(c,r,i)].start.contains(read),
        finish.contains(c.last().end),
    ensures out.0<out.1<out.2,(r.action)(out.0)==Change::End(h,b),
        (r.action)(out.1)==Change::Release(h),(r.action)(out.2)==Change::Finish,
        finish.contains(read),
{
    assert(step(r,0));
    assert((r.state)(0).live.contains(h));
    let (k,f)=final_cut(c,r);
    let j=release_of(r,0,h);
    assert(fair(r,0));
    let i=choose|i:nat|i>=0 && #[trigger] (r.action)(i)==Change::End(h,b);
    assert(step(r,i));
    if i>=j {prefix(r,j,i);assert(false);}
    assert(step(r,j));
    if j>k {prefix(r,k+1,j);}
    assert(records(c,r,j));
    let a=index(c,r,j);
    assert(c.last().end.contains(c[a].start));
    ThreadView::contains_trans(c.last().end,c[a].start,read);
    ThreadView::contains_trans(finish,c.last().end,read);
    (i,j,f)
}
}
