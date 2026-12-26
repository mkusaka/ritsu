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

spec fn inbox_context(x:Theft)->bool {
    let s=x.origin;
    let q=x.ready;
    let i=x.put;
    let j=x.steal;
    &&& chain(q,0,j) && 0<=i<j
    &&& !ticket(s.index)(q[0].previous)
    &&& q[i].order==commit() && q[j].order==commit()
    &&& x.initialized.contains(s.mask[s.claim].end)
    &&& x.full.start.contains(x.initialized)
    &&& q[i].start.contains(x.full.end)
    &&& probe(x.read,x.full,false,q[j].end)
    &&& emptied(x.read,x.empty)
}
spec fn probe_context(x:Theft)->bool {
    inbox_context(x) && newest(x.ready,ticket(x.origin.index),x.put,x.steal)
}
spec fn moved_slot(x:Theft)->bool {
    probe_context(x) && removed(x.ready[x.steal],ticket(x.origin.index))
}
spec fn slot_context(x:Theft,d:LeaseTrace)->bool {
    let s=x.origin;
    &&& inbox_context(x)
    &&& holds(s) && holds(d)
    &&& s.mask[s.claim].before.loc()!=d.mask[d.claim].before.loc()
    &&& x.ready[x.steal].start.contains(d.mask[d.claim].end)
    &&& s.mask[s.release].start.contains(x.empty.end)
}
spec fn transfer_context(x:Theft,d:LeaseTrace)->bool {
    slot_context(x,d) && probe_context(x)
}
spec fn shipped(x:Theft,d:LeaseTrace)->bool {
    transfer_context(x,d) && moved_slot(x)
}
spec fn landed(x:Theft,d:LeaseTrace)->bool {
    let released=x.origin.mask[x.origin.release].end;
    &&& released.contains(x.empty.end) && released.contains(d.mask[d.claim].end)
    &&& released.contains(x.initialized) && x.empty.end.contains(x.initialized)
}

spec fn crossing(x:Theft,a:Admission,r:Round)->bool {
    let s=x.origin;
    let d=a.trace;
    let w=r.f.wakes[0];
    &&& shipped(x,d)
    &&& reuse_after(s,x.reuse) && reuse_after(d,a.next)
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

proof fn stolen(x:Theft,d:LeaseTrace)
    requires shipped(x,d),
    ensures source(x.ready,ticket(x.origin.index),x.put,x.steal),
        accepted(x.read,x.full,false),landed(x,d),
{
    reveal(linked);
    let q=x.ready;
    let i=x.put;
    let j=x.steal;
    let s=x.origin;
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
    ThreadView::contains_trans(release.end,empty.end,reserved);
    ThreadView::contains_trans(release.end,empty.end,x.initialized);
}

proof fn start_stolen(x:Theft,a:Admission,r:Round)
    requires crossing(x,a,r),landed(x,a.trace),
    ensures paired(a,r),r.initial.gate.start.contains(x.initialized),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        x.origin.mask[x.reuse].end.contains(x.initialized),
{
    let s=x.origin;
    let d=a.trace;
    let release=s.mask[s.release];
    let empty=x.empty;
    ThreadView::contains_trans(r.initial.gate.start,release.end,d.mask[d.claim].end);
    ThreadView::contains_trans(r.initial.gate.start,release.end,x.initialized);
    sees_cleanup(s,x.reuse,empty.end);
    ThreadView::contains_trans(s.mask[x.reuse].end,empty.end,x.initialized);
}
}
