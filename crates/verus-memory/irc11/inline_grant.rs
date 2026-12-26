// In a projected single-slot history, queue or mask RMWs do not replace
// the payload. The publishing worker has observed its own prior store.
include!("inline_route.rs");
verus! {
#[verifier::reject_recursive_types(T)]
struct Path<T> {
    q:Seq<Rmw<T>>,
    before:Seq<Snapshot>,
    after:Seq<Snapshot>,
    present:spec_fn(T)->bool,
    pooled:Phase,
}

spec fn edge<T>(p:Path<T>,k:int)->bool {
    let a=p.before[k];
    let b=p.after[k];
    let r=p.q[k];
    &&& slot_step(a.phase,b.phase) || a.phase==b.phase
    &&& a.tag==b.tag
    &&& (p.present)(r.previous)==(a.phase==p.pooled)
    &&& (p.present)(r.next)==(b.phase==p.pooled)
    &&& ((a.phase==Phase::Initialized || a.phase==Phase::Returned) && a.phase!=b.phase)
        ==> r.start.contains(a.tag.end)
}
spec fn path<T>(p:Path<T>,s:int,j:int)->bool {
    &&& chain(p.q,s,j)
    &&& p.pooled==Phase::Published || p.pooled==Phase::Free
    &&& p.before.len()==p.q.len() && p.after.len()==p.q.len()
    &&& forall|k:int|s<=k<=j ==> #[trigger] edge(p,k)
    // A slot that remains pooled cannot be mutated between two RMWs.
    &&& forall|k:int|s<=k<j && #[trigger] p.after[k].phase==p.pooled ==>
        p.before[k+1]==p.after[k]
}
proof fn same_tag<T>(p:Path<T>,i:int,j:int)
    requires path(p,i,j),source(p.q,p.present,i,j),
    ensures p.q[i].start.contains(p.before[j].tag.end),
        p.before[j].phase==p.pooled,p.before[i].tag==p.before[j].tag,
    decreases j-i,
{
    assert(edge(p,i));
    assert(p.after[i].phase==p.pooled);
    assert(p.before[i].phase==Phase::Initialized || p.before[i].phase==Phase::Returned);
    if i+1<j {
        reveal(linked);
        assert(source(p.q,p.present,i,j-1));
        same_tag(p,i,j-1);
        assert(edge(p,j-1));
        assert((p.present)(p.q[j-1].previous));
        assert(p.after[j-1].phase==p.pooled);
    }
}

proof fn dispatch<T>(p:Path<T>,s:int,j:int)->(i:int)
    requires path(p,s,j),!(p.present)(p.q[s].previous),removed(p.q[j],p.present),
        forall|k:int|s<=k<j && #[trigger] granted(p.q[k],p.present) ==> sends(p.q[k]),
        receives(p.q[j]),
    ensures source(p.q,p.present,i,j),s<=i,
        p.before[j].tag==p.before[i].tag,p.before[j].phase==p.pooled,
        p.q[j].end.contains(p.before[j].tag.end),
        forall|h:int| #[trigger] source(p.q,p.present,h,j) ==> h==i,
{
    let i=origin(p.q,p.present,s,j);
    same_tag(p,i,j);
    visible(p.q,i,j);
    ThreadView::contains_trans(p.q[j].end,p.q[i].start,p.before[j].tag.end);
    assert forall|h:int| #[trigger] source(p.q,p.present,h,j) implies h==i by {
        unique(p.q,p.present,h,i,j);
    }
    i
}

spec fn attempt(op:Probe,push:bool,tag:Publish,view:ThreadView)->bool {
    match op {
            Probe::Success(c)=>winner(c,push) && c.before==tag.after
                && c.start.contains(view),
            Probe::Failure(a)=>retry::missed(a) && a.expected==orders::state(push).0 &&
                a.order==orders::miss() && a.points==tag.after && a.start.contains(view),
    }
}

proof fn consume_grant<T>(p:Path<T>,s:int,j:int,op:Probe,push:bool)
    requires path(p,s,j),!(p.present)(p.q[s].previous),removed(p.q[j],p.present),
        forall|k:int|s<=k<j && #[trigger] granted(p.q[k],p.present) ==> sends(p.q[k]),
        receives(p.q[j]),consistent(p.before[j]),push==(p.pooled==Phase::Free),
        attempt(op,push,p.before[j].tag,p.q[j].end),
    ensures accepted(op,p.before[j].tag,push),
{
    let i=dispatch(p,s,j);
    let tag=p.before[j].tag;
    orders::dual(push);
    assert(resident(p.pooled)==!push);
    must_win(op,tag,push,p.q[j].end);
}

proof fn take(p:Path<u64>,id:u8,j:int,op:Probe)
    requires id<7,p.present==ticket(id),p.pooled==Phase::Published,
        path(p,0,j),!ticket(id)(p.q[0].previous),removed(p.q[j],ticket(id)),
        forall|k:int|0<=k<=j ==> #[trigger] p.q[k].order==commit(),
        consistent(p.before[j]),attempt(op,false,p.before[j].tag,p.q[j].end),
    ensures accepted(op,p.before[j].tag,false),
{
    consume_grant(p,0,j,op,false);
}

proof fn offer(p:Path<u8>,id:u8,s:int,j:int,op:Probe)
    requires id<7,p.present==bit(id),p.pooled==Phase::Free,
        path(p,s,j),!bit(id)(p.q[s].previous),removed(p.q[j],bit(id)),
        forall|k:int|s<=k<j && #[trigger] granted(p.q[k],p.present) ==> p.q[k].order==recycle_order(),
        p.q[j].order==reserve_order(),
        consistent(p.before[j]),attempt(op,true,p.before[j].tag,p.q[j].end),
    ensures accepted(op,p.before[j].tag,true),
{
    consume_grant(p,s,j,op,true);
}
}
