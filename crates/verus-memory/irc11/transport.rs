// Specialize the generic visibility theorems with the orderings
// compiled into tickets::Word.
include!("retry.rs");
include!("../src/queue_orders.rs");
macro_rules! ticket_spec {
    ($load:ident,$win:ident,$loss:ident) => {
        verus! {
            spec fn snapshot()->Ordering {Ordering::$load}
            spec fn commit()->Ordering {Ordering::$win}
            spec fn refresh_order()->Ordering {Ordering::$loss}
        }
    };
}
ticket_orderings!(ticket_spec);

verus! {
proof fn parameters()
    ensures snapshot()==Ordering::Acquire,commit()==Ordering::AcqRel,
        refresh_order()==Ordering::Acquire,
{}

// Observation of an unchanged candidate can settle at the load, before
// another worker updates the queue. A close followed by owner pops is
// one such example. The same edge holds for a failing CAS.
proof fn snapshot_sees_publish(
    q:Seq<Rmw<u64>>,first:int,last:int,
    start:ThreadView,end:ThreadView,observed:u64,msg:ThreadView,
)
    requires chain(q,first,last),q[first].order==commit(),
        load_acquire(q[last].after,start,end,observed,q[last].op.load_timestamp+1,msg),
    ensures observed==q[last].next,end.contains(q[first].start),
{
    reveal(linked);
    let c=q[last];
    carries(q,first,last);
    assert(c.after.hist().get(c.op.load_timestamp+1)==Some((c.next,c.op.store_message_view)));
    ThreadView::contains_trans(end,msg,q[first].start);
}

proof fn retry_sees_publish(
    q:Seq<Rmw<u64>>,first:int,last:int,
    a:retry::Attempt<u64>,
)
    requires chain(q,first,last),q[first].order==commit(),retry::missed(a),
        a.order==refresh_order(),a.points==q[last].after,
        a.op.load_timestamp==q[last].op.load_timestamp+1,
    ensures a.post==a.points,a.actual==q[last].next,a.end.contains(q[first].start),
{
    snapshot_sees_publish(q,first,last,a.start,a.end,a.actual,a.op.load_message_view);
}
}
