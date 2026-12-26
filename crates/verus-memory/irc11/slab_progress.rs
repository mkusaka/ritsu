// Admit no new logical groups in this suffix. Every scheduled group
// debit corresponds to one successful AcqRel CAS, including admission.
include!("slab.rs");
include!("../proofs/support/retirement.rs");

verus! {
spec fn pos(r:Suffix,i:nat)->int {(r.state)(0).live.len()-(r.state)(i).live.len()}
spec fn recorded(c:Seq<Rmw<usize>>,r:Suffix,i:nat)->bool {
    (r.action)(i) is Release ==> 0<=pos(r,i)<c.len()
}
spec fn synchronized(c:Seq<Rmw<usize>>,r:Suffix)->bool {
    &&& service(r)
    &&& retiring(c,0,c.len()-1)
    &&& c[0].previous==(r.state)(0).live.len()
    &&& (r.action)(0)==Change::Release(0nat)
    &&& forall|i:nat| #[trigger] recorded(c,r,i)
}

proof fn final_group(c:Seq<Rmw<usize>>,r:Suffix)->(out:(nat,nat))
    requires synchronized(c,r),
    ensures out.0<out.1,(r.action)(out.0) is Release,(r.action)(out.1)==Change::Finish,
        (r.state)(out.0+1).live.is_empty(),
        pos(r,out.0)==c.len()-1,c.last().previous==1,c.last().next==0,
        c.len()==(r.state)(0).live.len(),
        forall|j:int|0<=j<c.len()-1 ==> #[trigger] c[j].previous>1,
        forall|j:int|0<=j<c.len() ==> c.last().end.contains(#[trigger] c[j].start),
{
    reveal(linked);
    assert(step(r,0));
    let (k,f)=terminal(r);
    assert(recorded(c,r,k));
    remaining(c,0,c.len()-1);
    assert(c[0].order==Ordering::AcqRel);
    assert(c.last().order==Ordering::AcqRel);
    assert(c[0].previous==c[0].next+1);
    assert(c.last().previous==c.last().next+1);
    assert(pos(r,k)==c.len()-1);
    assert forall|j:int|0<=j<c.len() implies c.last().end.contains(#[trigger] c[j].start) by {
        acquire_span(c,j,c.len()-1);
    }
    (k,f)
}

fn elected<K>(key:K,previous:usize,Ghost(c):Ghost<Seq<Rmw<usize>>>,Ghost(r):Ghost<Suffix>)
    ->(out:Option<K>)
    requires synchronized(c,r),previous==c.last().previous,
    ensures out==Some(key),
{
    proof {final_group(c,r);assert(c[0].order==Ordering::AcqRel);assert(c[0].previous==c[0].next+1);}
    decide(previous,key,Ghost(c),Ghost(0int),Ghost(c.len()-1))
}
}

verus! {
proof fn group_read(c:Seq<Rmw<usize>>,r:Suffix,h:nat,b:nat,read:ThreadView)->(out:(nat,nat,nat))
    requires synchronized(c,r),(r.state)(0).loans.contains((h,b)),
        forall|i:nat| #[trigger] (r.action)(i)==Change::Release(h) && 0<=pos(r,i)<c.len() ==> c[pos(r,i)].start.contains(read),
    ensures out.0<out.1<out.2,(r.action)(out.0)==Change::End(h,b),
        (r.action)(out.1)==Change::Release(h),(r.action)(out.2)==Change::Finish,
        c.last().end.contains(read),
{
    assert(step(r,0));
    let (k,f)=final_group(c,r);
    let j=release_of(r,0,h);
    assert(fair(r,0));
    let i=choose|i:nat| #[trigger] (r.action)(i)==Change::End(h,b);
    if i>=j {prefix(r,j,i);assert(step(r,i));assert(false);}
    if j>k {prefix(r,k+1,j);assert(step(r,j));assert(false);}
    assert(recorded(c,r,j));
    ThreadView::contains_trans(c.last().end,c[pos(r,j)].start,read);
    (i,j,f)
}

proof fn retry_bound(c:Seq<Rmw<usize>>,r:Suffix,x:Seq<retry::Attempt<usize>>)
    requires synchronized(c,r),retry::losses(x,0,x.len()-1),
        x[0].op.load_timestamp>=c[0].op.load_timestamp+1,
        x.last().points==c.last().after,
        c.last().after.hist().is_max_timestamp(c.last().op.load_timestamp+1),
    ensures x.len()<=(r.state)(0).live.len(),
{
    final_group(c,r);
    assert(c[0].order==Ordering::AcqRel);
    bounded_after_retirement(c,0,c.len()-1,x,0,x.len()-1);
}
}
