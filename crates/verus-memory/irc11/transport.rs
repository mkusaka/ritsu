// Specialize the generic visibility theorems with the orderings
// compiled into IndexQueue, tickets::Word and BoxQueue.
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
macro_rules! box_spec {
    ($swap:ident,$load:ident,$claim:ident,$retire:ident) => {
        verus! {
            spec fn exchange()->Ordering {Ordering::$swap}
            spec fn inspect()->Ordering {Ordering::$load}
            spec fn reserve_order()->Ordering {Ordering::$claim}
            spec fn recycle_order()->Ordering {Ordering::$retire}
        }
    };
}
ticket_orderings!(ticket_spec);
box_orderings!(box_spec);

verus! {
proof fn parameters()
    ensures snapshot()==Ordering::Acquire,commit()==Ordering::AcqRel,
        refresh_order()==Ordering::Acquire,exchange()==Ordering::AcqRel,
        inspect()==Ordering::Relaxed,reserve_order()==Ordering::Acquire,
        recycle_order()==Ordering::Release,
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

// A successful reservation acquires the preceding release of its
// credit. Publication and the destructive pointer take then carry the
// initialized payload across the two other atomic locations.
proof fn reuse<T>(
    old:Rmw<*mut T>,put:Rmw<*mut T>,take:Rmw<*mut T>,
    mask:Seq<Rmw<u8>>,release:int,reserve:int,
    fifo:Seq<Rmw<u64>>,publish:int,claim:int,
    empty:*mut T,initialized:ThreadView,
)
    requires valid(old),valid(put),valid(take),adjacent(old,put),adjacent(put,take),
        old.next==empty,take.next==empty,put.order==exchange(),take.order==exchange(),
        put.start.contains(initialized),
        chain(mask,release,reserve),release<reserve,
        mask[release].order==recycle_order(),mask[reserve].order==reserve_order(),
        mask[release].start.contains(old.end),put.start.contains(mask[reserve].end),
        chain(fifo,publish,claim),publish<claim,
        fifo[publish].order==commit(),fifo[claim].order==commit(),
        fifo[publish].start.contains(put.end),take.start.contains(fifo[claim].end),
    ensures put.previous==empty,take.previous==put.next,
        take.end.contains(initialized),take.start.contains(put.end),
        put.start.contains(old.end),
{
    reused_cell(old,put,take,mask,release,reserve,fifo,publish,claim,empty,initialized);
}
}

verus! {
// Mask modification order contains reservation CAS successes and ORs.
// Once the seal OR is present no successful CAS can consume a credit,
// even if its speculative Relaxed load observed an earlier open byte.
spec fn mask_write(c:Rmw<u8>)->bool {
    (c.order==reserve_order() && c.previous<128)
    || (c.order==recycle_order() && exists |bits:u8|c.next==c.previous|bits)
}
proof fn sealed(mask:Seq<Rmw<u8>>,seal:int,j:int)
    requires chain(mask,seal,j),
        mask[seal].next==mask[seal].previous | 128u8,
        mask[seal].order==recycle_order(),
        forall|k:int|seal<k<=j ==> mask_write(#[trigger] mask[k]),
    ensures mask[j].next>=128,mask[j].order==recycle_order(),
    decreases j-seal,
{
    reveal(linked);
    let current=mask[j];
    let old=current.previous;
    let new=current.next;
    if j==seal {
        assert(new>=128u8) by(bit_vector) requires new==old|128u8;
    } else {
        sealed(mask,seal,j-1);
        link(mask[j-1],current);
        assert(old>=128);
        let bits=choose|bits:u8|new==old|bits;
        assert(new>=128u8) by(bit_vector) requires new==old|bits,old>=128u8;
    }
}
}
