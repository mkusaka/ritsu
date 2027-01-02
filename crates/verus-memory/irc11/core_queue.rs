// reserve.rs. iRC11 has no SC fences. Project their order explicitly:
// a load after the later fence cannot read before the earlier announcement
// in that flag's modification order. GenMC checks the concrete fences.
include!("queue.rs");
verus! {
proof fn announcements(local_fence:int, peer_fence:int, local_set:nat, peer_set:nat,
                       seen_local:nat, seen_peer:nat)
    requires local_fence != peer_fence,
        !cfg!(missing_fence) && local_fence < peer_fence ==> seen_local >= local_set,
        peer_fence < local_fence ==> seen_peer >= peer_set,
        // Both successful observations read false, not the true announcement.
        seen_local != local_set, seen_peer != peer_set,
    ensures seen_local > local_set || seen_peer > peer_set,
{}

// Each side alternates set and clear. Between successive clears, the
// owner's program order or a peer acquiring the preceding clear carries
// the last exit. Include failed announcements and abandoned reservations.
struct Clear {
    before: AtomicPointsTo<bool>, after: AtomicPointsTo<bool>,
    exit: ThreadView, published: ThreadView, msg: ThreadView, ts: nat,
}
spec fn released(c:Clear) -> bool {
    store_release(c.before,c.after,c.exit,c.published,false,c.ts,c.msg)
}
proof fn peer_handoff(c:Clear, claim:Rmw<bool>)
    requires released(c), valid(claim), claim.order == Ordering::Acquire,
        claim.previous == false, claim.next == true,
        claim.before == c.after, claim.op.load_timestamp == c.ts,
    ensures claim.end.contains(c.exit),
{
    history_insert_contains_inserted_timestamp(c.before.hist(),c.ts,false,c.msg);
    assert(claim.op.load_message_view == c.msg);
    ThreadView::contains_strict_contains(c.published,c.exit);
    ThreadView::contains_strict_contains(claim.op.store_message_view,claim.op.load_message_view);
    ThreadView::contains_trans(claim.op.store_message_view,c.published,c.exit);
    ThreadView::contains_trans(claim.end,claim.op.store_message_view,c.exit);
}
proof fn carry(xs:Seq<Clear>, i:int, j:int)
    requires 0 <= i < j < xs.len(),
        forall|k:int| i < k <= j ==> #[trigger] xs[k].exit.contains(xs[k-1].exit),
    ensures xs[j].exit.contains(xs[i].exit),
    decreases j-i,
{
    assert(xs[j].exit.contains(xs[j-1].exit));
    if i+1 < j {
        carry(xs,i,j-1);
        ThreadView::contains_trans(xs[j].exit,xs[j-1].exit,xs[i].exit);
    }
}
// Project a false read after the chosen announcement to the clear it
// reads, not necessarily the latest. Its message survives later stores.
proof fn crossing(xs:Seq<Clear>, i:int, j:int, flag:AtomicPointsTo<bool>,
                  start:ThreadView, end:ThreadView, message:ThreadView, set:nat)
    requires 0 <= i < xs.len(), 0 <= j < xs.len(),
        forall|k:int| 0 <= k < i ==> #[trigger] xs[k].ts < set,
        xs[j].ts > set, released(xs[j]),
        forall|k:int| i < k <= j ==> #[trigger] xs[k].exit.contains(xs[k-1].exit),
        flag.hist().get(xs[j].ts) == xs[j].after.hist().get(xs[j].ts),
        load_acquire(flag,start,end,false,xs[j].ts,message),
    ensures end.contains(xs[i].exit),
{
    let c = xs[j];
    assert(j >= i);
    history_insert_contains_inserted_timestamp(c.before.hist(),c.ts,false,c.msg);
    assert(message == c.msg);
    ThreadView::contains_strict_contains(c.published,c.exit);
    ThreadView::contains_trans(end,c.published,c.exit);
    if j > i {
        carry(xs,i,j);
        ThreadView::contains_trans(end,c.exit,xs[i].exit);
    }
}
}
