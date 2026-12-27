// Project the read-only half of a nonspurious CAS miss from one
// physical load. No failed compare_exchange wrapper is invoked. A
// matching read alone gives no evidence of a successful exchange.
verus! {
spec fn read_cut<T>(points:AtomicPointsTo<T>,expected:T,actual:T,
    before:ThreadView,after:ThreadView,acquire:ThreadView,ld:LoadData,order:Ordering)
    ->retry::Attempt<T>
{
    retry::Attempt{
        points,post:points,start:before,end:after,acquire,expected,actual,order,
        op:UpdateData{load_timestamp:ld.timestamp,load_message_view:ld.message_view,
            store_message_view:after,intermediate_thread_view:after},
    }
}

// One timestamp cannot supply both the requested and returned values.
// This is why the current-word wrapper premise is never combined with
// the actual-word relation.
proof fn excludes_expected<T>(a:retry::Attempt<T>)
    requires retry::missed(a),
    ensures !update_fail(a.points,a.post,a.start,a.end,a.acquire,a.expected,a.order,a.op),
{
    assert(a.points.hist().get(a.op.load_timestamp)==Some((a.actual,a.op.load_message_view)));
    if update_fail(a.points,a.post,a.start,a.end,a.acquire,a.expected,a.order,a.op) {
        assert(a.points.hist().get(a.op.load_timestamp)==Some((a.expected,a.op.load_message_view)));
    }
}
}
