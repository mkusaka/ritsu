// Cross-thread admission starts in a different lock-free inbox. Link
// its packed claim to AtomicSlot, then both returned admission leases.
include!("worker_transfer.rs");
include!("../proofs/support/slot_route.rs");
verus! {
struct Theft {
    origin:LeaseTrace,
    reuse:int,
    ready:Seq<Rmw<u64>>,
    put:int,
    steal:int,
    full:Publish,
    read:Probe,
    empty:Publish,
    initialized:ThreadView,
}

spec fn emptied(p:Probe,e:Publish)->bool {
    &&& committed(e) && e.value==orders::state(false).1
    &&& match p {
        Probe::Failure(_)=>true,
        Probe::Success(c)=>e.before==c.after && e.start.contains(c.end),
    }
}

spec fn moved_slot(x:Theft)->bool {
    let s=x.origin;
    let q=x.ready;
    let i=x.put;
    let j=x.steal;
    &&& chain(q,0,j) && newest(q,ticket(s.index),i,j)
    &&& !ticket(s.index)(q[0].previous) && removed(q[j],ticket(s.index))
    &&& q[i].order==commit() && q[j].order==commit()
    &&& x.initialized.contains(s.mask[s.claim].end)
    &&& x.full.start.contains(x.initialized)
    &&& q[i].start.contains(x.full.end)
    &&& probe(x.read,x.full,false,q[j].end)
    &&& emptied(x.read,x.empty)
}
spec fn crossing(x:Theft,a:Admission,r:Round)->bool {
    let s=x.origin;
    let d=a.trace;
    let w=r.f.wakes[0];
    &&& moved_slot(x)
    &&& reuse_after(s,x.reuse) && reuse_after(d,a.next)
    &&& s.mask[s.claim].before.loc()!=d.mask[d.claim].before.loc()
    &&& x.ready[x.steal].start.contains(d.mask[d.claim].end)
    &&& s.mask[s.release].start.contains(x.empty.end)
    &&& r.initial.gate.start.contains(s.mask[s.release].end)
    &&& a.cleaned.contains(w.gate[w.begin].end)
    &&& d.mask[d.release].start.contains(a.cleaned)
    &&& r.finish.start.contains(d.mask[d.release].end)
}

// Every successful RMW preserves its executing thread's prior view.
proof fn retained<T>(c:Rmw<T>)
    requires valid(c),
    ensures c.end.contains(c.start),
{
    ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
    ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
}

proof fn stolen(x:Theft,a:Admission,r:Round)
    requires crossing(x,a,r),
    ensures source(x.ready,ticket(x.origin.index),x.put,x.steal),
        accepted(x.read,x.full,false),paired(a,r),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        x.origin.mask[x.reuse].end.contains(x.initialized),
        r.initial.gate.start.contains(x.initialized),
{
    reveal(linked);
    let q=x.ready;
    let i=x.put;
    let j=x.steal;
    let s=x.origin;
    let d=a.trace;
    let reserved=d.mask[d.claim].end;
    latest_grant(q,ticket(s.index),0,i,j);
    consume(x.full,x.read,q,i,j);
    retained(q[j]);
    ThreadView::contains_trans(q[j].end,q[j].start,reserved);
    if let Probe::Success(c)=x.read {
        retained(c);
        ThreadView::contains_trans(c.start,q[j].end,reserved);
        ThreadView::contains_trans(c.end,c.start,reserved);
        ThreadView::contains_trans(x.empty.start,c.end,reserved);
        ThreadView::contains_trans(c.end,x.full.start,x.initialized);
        ThreadView::contains_trans(x.empty.start,c.end,x.initialized);
    }
    let empty=x.empty;
    ThreadView::contains_strict_contains(empty.end,empty.start);
    ThreadView::contains_trans(empty.end,empty.start,x.initialized);
    ThreadView::contains_trans(empty.end,empty.start,reserved);
    let release=s.mask[s.release];
    retained(release);
    ThreadView::contains_trans(release.end,release.start,empty.end);
    ThreadView::contains_trans(r.initial.gate.start,release.end,empty.end);
    ThreadView::contains_trans(r.initial.gate.start,empty.end,reserved);
    ThreadView::contains_trans(r.initial.gate.start,empty.end,x.initialized);
    sees_cleanup(s,x.reuse,empty.end);
    ThreadView::contains_trans(s.mask[x.reuse].end,empty.end,x.initialized);
}
}
