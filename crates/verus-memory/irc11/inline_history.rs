// Successive owners can be separated by arbitrary exports of the slot
// view through different queue and reservation words. Failed unrelated
// probes leave the tag history unchanged and can be omitted.
include!("inline.rs");

verus! {
enum Route {
    Ticket(Seq<Rmw<u64>>,int,int),
    Mask(Seq<Rmw<u8>>,int,int),
    Rollback,
}
struct Event {
    route:Route,
    from:Publish,
    to:Publish,
    push:bool,
    op:Probe,
    view:ThreadView,
}

spec fn routed(e:Event)->bool {
    match e.route {
        Route::Ticket(q,i,j)=> {
            &&& !e.push && chain(q,i,j) && i<j
            &&& q[i].order==commit() && q[j].order==commit()
            &&& q[i].start.contains(e.from.end) && e.view==q[j].end
        },
        Route::Mask(m,i,j)=> {
            &&& e.push && chain(m,i,j) && i<j
            &&& m[i].order==recycle_order() && m[j].order==reserve_order()
            &&& m[i].start.contains(e.from.end) && e.view==m[j].end
        },
        Route::Rollback=> !e.push && e.view.contains(e.from.end),
    }
}
proof fn acquired(e:Event)
    requires routed(e),
    ensures e.view.contains(e.from.end),
{
    match e.route {
        Route::Ticket(q,i,j)=>published(q,i,j,e.from.end),
        Route::Mask(m,i,j)=>recycle(m,i,j,e.from.end),
        Route::Rollback=>{},
    }
}

spec fn ordered(e:Event)->bool {
    routed_probe(e) && e.from.value==orders::state(e.push).0
}
spec fn routed_probe(e:Event)->bool {
    &&& routed(e)
    &&& match e.op {
        Probe::Success(c)=> {
            &&& winner(c,e.push)
            &&& c.before==e.from.after
            &&& c.start.contains(e.view)
            &&& committed(e.to)
            &&& e.to.before==c.after
            &&& e.to.start.contains(c.end)
            &&& e.to.value==orders::state(e.push).1
        },
        Probe::Failure(a)=> {
            &&& retry::missed(a) && a.expected==orders::state(e.push).0
            &&& a.order==orders::miss()
            &&& a.points==e.from.after
            &&& a.start.contains(e.view)
        },
    }
}

proof fn latest(a:AtomicPointsTo<u8>,b:AtomicPointsTo<u8>,i:nat,j:nat,x:u8,m:ThreadView)
    requires a.hist().is_max_timestamp(i),i<j,store_insert_history(a,b,x,j,m),
    ensures b.hist().is_max_timestamp(j),
{
    history_insert_contains_inserted_timestamp(a.hist(),j,x,m);
    assert forall|t:nat| #[trigger] b.hist().contains_timestamp(t) implies t<=j by {
        history_insert_contains_timestamp_cases(a.hist(),j,x,m,t);
    }
}

proof fn transition(e:Event)
    requires ordered(e),committed(e.from),e.from.after.hist().is_max_timestamp(e.from.time),
    ensures committed(e.to),e.to.after.hist().is_max_timestamp(e.to.time),
        e.to.time>=e.from.time+2,e.to.end.contains(e.from.end),
        accepted(e.op,e.from,e.push),
{
    acquired(e);
    must_win(e.op,e.from,e.push,e.view);
    if let Probe::Success(c)=e.op {
        let busy=c.op.load_timestamp+1;
        latest(c.before,c.after,e.from.time,busy,c.next,c.op.store_message_view);
        c.after.get_timestamp_monotonic(e.to.start,c.end);
        assert(busy<e.to.time);
        latest(e.to.before,e.to.after,busy,e.to.time,e.to.value,e.to.msg);
        ThreadView::contains_trans(c.start,e.view,e.from.end);
        ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
        ThreadView::contains_trans(c.end,c.start,e.from.end);
        ThreadView::contains_trans(e.to.start,c.end,e.from.end);
        ThreadView::contains_strict_contains(e.to.end,e.to.start);
        ThreadView::contains_trans(e.to.end,e.to.start,e.from.end);
    }
}

proof fn history(xs:Seq<Event>,j:int)
    requires 0<=j<xs.len(),committed(xs[0].from),
        xs[0].from.after.hist().is_max_timestamp(xs[0].from.time),
        forall|k:int|0<=k<=j ==> ordered(#[trigger] xs[k]),
        forall|k:int|0<k<=j ==> #[trigger] xs[k].from==xs[k-1].to,
    ensures committed(xs[j].to),xs[j].to.after.hist().is_max_timestamp(xs[j].to.time),
        xs[j].to.end.contains(xs[0].from.end),
        xs[j].to.time>=xs[0].from.time+2*(j+1),
        accepted(xs[j].op,xs[j].from,xs[j].push),
    decreases j,
{
    if j>0 { history(xs,j-1); }
    transition(xs[j]);
    if j>0 {
        ThreadView::contains_trans(xs[j].to.end,xs[j-1].to.end,xs[0].from.end);
    }
}
}

verus! {
// The initial EMPTY tag comes from construction, without a preceding
// reservation return. Slot creation and publication to the first
// producer are assumed to give the singleton history below.
proof fn first(points:AtomicPointsTo<u8>,time:nat,initial:ThreadView,p:Probe,tag:Publish)
    requires points.hist().is_singleton(time,(orders::state(true).0,initial)),
        match p {
            Probe::Success(c)=>winner(c,true) && c.before==points && committed(tag)
                && tag.before==c.after && tag.start.contains(c.end)
                && tag.value==orders::state(true).1,
            Probe::Failure(a)=>retry::missed(a) && a.expected==orders::state(true).0
                && a.order==orders::miss() && a.points==points,
        },
    ensures committed(tag),tag.after.hist().is_max_timestamp(tag.time),
        tag.time>=time+2,tag.value==orders::state(true).1,
        p is Success,
{
    assert(points.hist().is_max_timestamp(time));
    match p {
        Probe::Success(c)=>{
            assert(points.hist().contains_timestamp(c.op.load_timestamp));
            assert(c.op.load_timestamp==time);
            let busy=time+1;
            latest(c.before,c.after,time,busy,c.next,c.op.store_message_view);
            c.after.get_timestamp_monotonic(tag.start,c.end);
            latest(tag.before,tag.after,busy,tag.time,tag.value,tag.msg);
        }
        Probe::Failure(a)=>{
            assert(points.hist().contains_timestamp(a.op.load_timestamp));
            assert(a.op.load_timestamp==time);
            assert(a.actual==orders::state(true).0);
        }
    }
}
}
