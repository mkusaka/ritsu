// File-gate progress at the actual strong CAS observations. Only
// successful updates add timestamps. The gate is never reset in place.
include!("file_gate.rs");
use retry::Attempt;

verus! {
proof fn extend(c:Rmw<u8>,t:nat)
    requires valid(c),c.op.load_timestamp==t,c.before.hist().is_max_timestamp(t),
    ensures c.after.hist().is_max_timestamp(t+1),
{
    history_insert_contains_inserted_timestamp(c.before.hist(),t+1,c.next,c.op.store_message_view);
    assert forall|k:nat| #[trigger] c.after.hist().contains_timestamp(k) implies k<=t+1 by {
        history_insert_contains_timestamp_cases(c.before.hist(),t+1,c.next,c.op.store_message_view,k);
    }
}

// Every RMW comes from a legal transition. The chain may end before
// either owner completion or loss. No fairness of the winner is needed.
proof fn bound(cuts:Seq<Rmw<u8>>,actions:Seq<Action>,base:nat)
    requires cuts.len()>0,chain(cuts,0,cuts.len()-1),actions.len()==cuts.len(),
        cuts[0].previous==0,cuts[0].op.load_timestamp==base,
        cuts[0].before.hist().is_max_timestamp(base),
        forall|i:int|0<=i<cuts.len() ==> (
            #[trigger] cuts[i].order==winning_order() &&
            target(cuts[i].previous,actions[i])==Some(cuts[i].next)),
    ensures cuts.len()<=2,cuts.last().after.hist().is_max_timestamp(base+cuts.len()),
{
    reveal(linked);
    extend(cuts[0],base);
    if cuts.len()>=2 {
        link(cuts[0],cuts[1]);
        terminal_visibility(cuts,0,1,actions[0],actions[1]);
        extend(cuts[1],base+1);
        if cuts.len()>2 {
            link(cuts[1],cuts[2]);
            assert(target(cuts[1].next,actions[2]).is_none());
            assert(false);
        }
    }
}

// Reads and misses may have used shorter prefixes of the history.
proof fn progress(xs:Seq<Attempt<u8>>,cuts:Seq<Rmw<u8>>,actions:Seq<Action>,
    base:nat,points:AtomicPointsTo<u8>,before:ThreadView,loaded:ThreadView,time:nat,msg:ThreadView)
    requires cuts.len()>0,chain(cuts,0,cuts.len()-1),actions.len()==cuts.len(),
        cuts[0].previous==0,cuts[0].op.load_timestamp==base,
        cuts[0].before.hist().is_max_timestamp(base),
        forall|i:int|0<=i<cuts.len() ==> (
            #[trigger] cuts[i].order==winning_order() &&
            target(cuts[i].previous,actions[i])==Some(cuts[i].next)),
        xs.len()>0,retry::losses(xs,0,xs.len()-1),
        xs.last().points==cuts.last().after,
        forall|i:int|0<=i<xs.len() ==> #[trigger] xs[i].order==lost_order(),
        base<=time,load_acquire(points,before,loaded,xs[0].expected,time,msg),
        xs[0].points.loc()==points.loc(),xs[0].points.hist().get(time)==Some((if cfg!(stale_gate_control) {xs[0].actual} else {xs[0].expected},msg)),
        xs[0].start.contains(loaded),
    ensures xs.len()<=2,xs.len()+time<=base+cuts.len(),
        xs.last().end.contains(loaded),xs.last().post==xs.last().points,
{
    gate_acquires_initial_observation();
    bound(cuts,actions,base);
    let a=xs[0];
    a.points.get_timestamp_loc(points,loaded);
    a.points.get_timestamp_monotonic(a.start,loaded);
    assert(a.op.load_timestamp>time);
    retry::bounded(xs,0,xs.len()-1);
    retry::finite(xs,0,xs.len()-1,base+cuts.len());
    ThreadView::contains_trans(xs.last().end,a.start,loaded);
}
}
