// The reservation protocol excludes a concurrent replacement of this
// slot between publication and claim. Other slots may move freely.
include!("atomic_slot.rs");
verus! {
enum Probe {
    Success(Rmw<u8>),
    Failure(retry::Attempt<u8>),
}
spec fn probe(p:Probe,tag:Publish,push:bool,view:ThreadView)->bool {
    &&& committed(tag) && tag.after.hist().is_max_timestamp(tag.time)
    &&& tag.value==orders::state(push).0
    &&& match p {
        Probe::Success(c)=>winner(c,push) && c.before==tag.after && c.start.contains(view),
        Probe::Failure(a)=>retry::missed(a) && a.expected==orders::state(push).0 &&
            a.order==orders::miss() && a.points==tag.after && a.start.contains(view),
    }
}

// A CAS that fails spuriously would invalidate the worker's expect.
// Strong CAS, exclusive ownership and an acquired publication rule it
// out, even though the failure path itself only uses Relaxed.
proof fn must_win(p:Probe,tag:Publish,push:bool,view:ThreadView)
    requires probe(p,tag,push,view),view.contains(tag.end),
    ensures match p {
        Probe::Success(c)=>serves(tag,c,push) && c.end.contains(tag.start),
        Probe::Failure(_)=>false,
    },
{
    assert(tag.after.hist().get(tag.time)==Some((tag.value,tag.msg)));
    match p {
        Probe::Success(c)=>{
            ThreadView::contains_trans(c.start,view,tag.end);
            tag.after.get_timestamp_monotonic(c.start,tag.end);
            assert(tag.after.hist().contains_timestamp(c.op.load_timestamp));
            assert(c.op.load_timestamp==tag.time);
            acquire(tag,c,push);
        }
        Probe::Failure(a)=>{
            ThreadView::contains_trans(a.start,view,tag.end);
            tag.after.get_timestamp_monotonic(a.start,tag.end);
            assert(tag.after.hist().contains_timestamp(a.op.load_timestamp));
            assert(a.op.load_timestamp==tag.time);
            assert(a.actual==tag.value);
        }
    }
}

spec fn accepted(p:Probe,tag:Publish,push:bool)->bool {
    match p {
        Probe::Success(c)=>serves(tag,c,push) && c.end.contains(tag.start),
        Probe::Failure(_)=>false,
    }
}

proof fn consume(tag:Publish,p:Probe,q:Seq<Rmw<u64>>,publish:int,claim:int)
    requires chain(q,publish,claim),publish<claim,
        q[publish].order==commit(),q[claim].order==commit(),
        q[publish].start.contains(tag.end),probe(p,tag,false,q[claim].end),
    ensures accepted(p,tag,false),
{
    published(q,publish,claim,tag.end);
    must_win(p,tag,false,q[claim].end);
}

proof fn rollback(tag:Publish,p:Probe,local:ThreadView)
    requires local.contains(tag.end),probe(p,tag,false,local),
    ensures accepted(p,tag,false),
{
    must_win(p,tag,false,local);
}

proof fn reuse_inline(tag:Publish,p:Probe,mask:Seq<Rmw<u8>>,release:int,reserve:int)
    requires chain(mask,release,reserve),release<reserve,
        mask[release].order==recycle_order(),mask[reserve].order==reserve_order(),
        mask[release].start.contains(tag.end),probe(p,tag,true,mask[reserve].end),
    ensures accepted(p,tag,true),
{
    recycle(mask,release,reserve,tag.end);
    must_win(p,tag,true,mask[reserve].end);
}
}
