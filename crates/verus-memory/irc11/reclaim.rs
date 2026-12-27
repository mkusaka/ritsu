// Strong: the last releaser must see all earlier owners' writes, even
// across intervening successful Relaxed clone CAS operations.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;
use core::sync::atomic::Ordering;

include!("../src/strong_orders.rs");
verus! {
spec fn retain_order()->Ordering {RETAIN}
spec fn release_order()->Ordering {RELEASE}
spec fn observe_order()->Ordering {OBSERVE}
spec fn count_order()->Ordering {COUNT_READ}

struct Cut {
    before: AtomicPointsTo<usize>,
    after: AtomicPointsTo<usize>,
    previous: usize,
    next: usize,
    start: ThreadView,
    end: ThreadView,
    release: ThreadView,
    acquire: ThreadView,
    op: UpdateData,
}

spec fn decrement(c:Cut) -> bool { c.previous == c.next + 1 }

spec fn order(c:Cut) -> Ordering {
    if !decrement(c) {
        retain_order()
    } else if c.previous == 1 && cfg!(relaxed_control) {
        Ordering::Release
    } else {
        release_order()
    }
}

spec fn valid(c:Cut) -> bool {
    &&& c.previous > 0
    &&& (decrement(c) || c.next == c.previous + 1)
    &&& update_success(c.before, c.after, c.start, c.end, c.release, c.acquire,
                        c.previous, c.next, order(c), c.op)
}

// The input order is the modification order of successful RMWs at a
// single allocation. A failed CAS does not insert a history entry.
spec fn adjacent(a:Cut, b:Cut) -> bool {
    &&& a.after == b.before
    &&& a.op.load_timestamp + 1 == b.op.load_timestamp
}

proof fn link(a:Cut, b:Cut)
    requires valid(a), valid(b), adjacent(a,b),
    ensures a.next == b.previous,
        b.op.load_message_view == a.op.store_message_view,
{
    let t = a.op.load_timestamp + 1;
    assert(a.after.hist().get(t) == Some((a.next, a.op.store_message_view)));
    assert(b.before.hist().get(t) == Some((b.previous, b.op.load_message_view)));
}

spec fn chain(cuts: Seq<Cut>, i:int, j:int) -> bool {
    &&& 0 <= i <= j < cuts.len()
    &&& forall |k:int| i <= k <= j ==> valid(#[trigger] cuts[k])
    &&& forall |k:int| i <= k < j ==> adjacent(#[trigger] cuts[k], cuts[k+1])
}

proof fn carries(cuts:Seq<Cut>, i:int, j:int)
    requires chain(cuts,i,j), decrement(cuts[i]),
    ensures cuts[j].op.store_message_view.contains(cuts[i].start),
    decreases j - i,
{
    let first = cuts[i];
    let last = cuts[j];
    if i == j {
        let mid = first.op.intermediate_thread_view;
        ThreadView::contains_strict_contains(first.end, mid);
        ThreadView::contains_trans(first.end, mid, first.start);
        ThreadView::contains_trans(first.op.store_message_view, first.end, first.start);
    } else {
        carries(cuts,i,j-1);
        link(cuts[j-1],last);
        ThreadView::contains_strict_contains(last.op.store_message_view, last.op.load_message_view);
        ThreadView::contains_trans(last.op.store_message_view, last.op.load_message_view, first.start);
    }
}

// Expose the acquiring edge on one concrete update. Unfolding
// update_success under the quantified chain in last_owner also
// brings every unrelated history into the same solver query.
#[verifier::spinoff_prover]
proof fn final_acquire_edge(c:Cut)
    requires valid(c),order(c)==Ordering::AcqRel,
    ensures c.end.contains(c.op.store_message_view),
{}

// Keep the final inference independent of the quantified history.
// A release-only last update carries the predecessor's writes in
// its message, but need not import them into its local view.
#[verifier::spinoff_prover]
proof fn import_owner_message(cuts:Seq<Cut>,i:int,j:int)
    requires 0<=i<j<cuts.len(),cuts[j].previous==1,cuts[j].next==0,
        cuts[j].op.store_message_view.contains(cuts[i].start),
        order(cuts[j])==Ordering::AcqRel ==>
            cuts[j].end.contains(cuts[j].op.store_message_view),
    ensures cuts[j].end.contains(cuts[i].start),
{
    if order(cuts[j])==Ordering::AcqRel {
        ThreadView::contains_trans(cuts[j].end, cuts[j].op.store_message_view, cuts[i].start);
    }
}

#[verifier::spinoff_prover]
proof fn last_owner(cuts:Seq<Cut>, i:int, j:int)
    requires chain(cuts,i,j), i < j, decrement(cuts[i]),
        cuts[j].previous == 1, cuts[j].next == 0,
    ensures cuts[j].end.contains(cuts[i].start),
{
    carries(cuts,i,j);
    if order(cuts[j])==Ordering::AcqRel {
        final_acquire_edge(cuts[j]);
    }
    import_owner_message(cuts,i,j);
}

// A decrement from one cannot be followed by another successful
// update at the same allocation. A later allocation is a new identity.
proof fn no_resurrection(terminal:Cut, next:Cut)
    requires valid(terminal), terminal.next == 0, valid(next),
    ensures !adjacent(terminal,next),
{
    if adjacent(terminal,next) { link(terminal,next); }
}

// Instantiate view inclusion with the write observed by the destructor
// in the corresponding Loom schedule. No other writes to the payload.
proof fn destructor_reads_publication(
    cuts:Seq<Cut>, i:int, j:int,
    before:AtomicPointsTo<u64>, after:AtomicPointsTo<u64>,
    start:ThreadView, initial:ThreadView, release:ThreadView, msg:ThreadView,
    read:ThreadView, acquire:ThreadView, observed:ThreadView,
    initial_ts:nat, stored_ts:nat, observed_ts:nat, value:u64,
)
    requires chain(cuts,i,j), i < j, decrement(cuts[i]),
        cuts[j].previous == 1, cuts[j].next == 0,
        before.hist().is_singleton(initial_ts, (0u64, initial)),
        before.get_timestamp(start) == Some(initial_ts),
        store_relaxed(before, after, start, cuts[i].start, release,
            42u64, stored_ts, msg),
        load_relaxed(after, cuts[j].end, read, acquire, value, observed_ts, observed),
    ensures value == 42,
{
    last_owner(cuts,i,j);
    after.get_timestamp_monotonic(cuts[j].end, cuts[i].start);
    assert(after.hist().contains_timestamp(observed_ts));
    history_insert_contains_timestamp_cases(
        before.hist(), stored_ts, 42u64, msg, observed_ts);
    assert(observed_ts <= stored_ts);
    assert(after.hist().get(stored_ts) == Some((42u64, msg)));
}

}
fn main() {}

verus! {
// Between the locked owner debit and the count check, only a clone
// borrowing an active owner or the nonfinal CAS can update this counter.
spec fn window(cuts:Seq<Cut>, i:int, j:int) -> bool {
    &&& chain(cuts,i,j)
    &&& decrement(cuts[i]) && cuts[i].previous>=2
    &&& cuts[i].before.hist().is_max_timestamp(cuts[i].op.load_timestamp)
    &&& forall |k:int| i<k<=j ==> #[trigger] cuts[k].previous>=2 &&
        (decrement(cuts[k]) ==> cuts[k].previous>2)
}

// A stale observation can select any entry since the locked debit.
// Adjacent RMWs preserve every older entry and insert exactly one new one.
proof fn count_window(cuts:Seq<Cut>, i:int, j:int, ts:nat, count:usize, msg:ThreadView)
    requires window(cuts,i,j),ts>=cuts[i].op.load_timestamp+1,
        cuts[j].after.hist().get(ts)==Some((count,msg)),
    ensures (count==1)==(cuts[i].previous==2),
        cuts[i].previous==2 ==> i==j,
    decreases j-i,
{
    let c=cuts[j];
    let written=c.op.load_timestamp+1;
    assert(c.after.hist().contains_timestamp(ts));
    history_insert_contains_timestamp_cases(c.before.hist(),written,c.next,c.op.store_message_view,ts);
    if j>i {
        link(cuts[j-1],c);
        if i+1==j {
            assert(c.previous>=2);
        } else {
            assert(cuts[i+1].previous>=2);
            link(cuts[i],cuts[i+1]);
        }
    }
    if ts==written {
        assert(c.after.hist().get(ts)==Some((c.next,c.op.store_message_view)));
        if i<j { assert(c.next>=2); }
    } else if i<j {
        assert(c.before.hist().get(ts)==Some((count,msg)));
        count_window(cuts,i,j-1,ts,count,msg);
    }
}

proof fn anchor_detachment(
    cuts:Seq<Cut>, i:int, j:int, start:ThreadView, end:ThreadView,
    count:usize, ts:nat, msg:ThreadView,
)
    requires window(cuts,i,j), start.contains(cuts[i].end),
        count_order()==Ordering::Acquire,load_acquire(cuts[j].after,start,end,count,ts,msg),
    ensures (count==1)==(cuts[i].previous==2),
        count==1 ==> i==j && end.contains(cuts[i].start),
{
    let a=cuts[i];
    let c=cuts[j];
    if i<j {
        same_counter(cuts,i,j);
    }
    c.after.get_timestamp_loc(a.after,a.end);
    c.after.get_timestamp_monotonic(start,a.end);
    assert(ts>=a.op.load_timestamp+1);
    count_window(cuts,i,j,ts,count,msg);
    if count==1 {
        assert(ts==a.op.load_timestamp+1) by {
            history_insert_contains_timestamp_cases(a.before.hist(),a.op.load_timestamp+1,
                a.next,a.op.store_message_view,ts);
        }
        carries(cuts,i,j);
        ThreadView::contains_trans(end,msg,a.start);
    }
}

proof fn same_counter(cuts:Seq<Cut>,i:int,j:int)
    requires chain(cuts,i,j),
    ensures cuts[i].after.loc()==cuts[j].after.loc(),
    decreases j-i,
{
    if i<j {same_counter(cuts,i,j-1);}
}
}

verus! {
// On detachment, the anchor's payload release is the very next RMW.
// All preceding release views reach the destructor, including those
// from successful fast drops separated by Relaxed clone operations.
proof fn weak_payload_destruction(
    cuts:Seq<Cut>, prior:int, i:int, j:int, start:ThreadView, end:ThreadView,
    count:usize, ts:nat, msg:ThreadView,
)
    requires window(cuts,i,j), start.contains(cuts[i].end),
        count_order()==Ordering::Acquire,load_acquire(cuts[j].after,start,end,count,ts,msg), count==1,
        chain(cuts,prior,j+1), prior<=i, decrement(cuts[prior]),
        decrement(cuts[j+1]),
    ensures cuts[j+1].previous==1, cuts[j+1].next==0,
        cuts[j+1].end.contains(cuts[prior].start),
        forall |next:Cut| valid(next) ==> !adjacent(cuts[j+1],next),
{
    anchor_detachment(cuts,i,j,start,end,count,ts,msg);
    link(cuts[j],cuts[j+1]);
    last_owner(cuts,prior,j+1);
    assert forall |next:Cut| valid(next) implies !adjacent(cuts[j+1],next) by {
        no_resurrection(cuts[j+1],next);
    }
}
}

verus! {
// Guard against making the load premises vacuous by changing the
// ordering in the shared Rust table.
proof fn checked_parameters()
    ensures retain_order()==Ordering::Relaxed,release_order()==Ordering::AcqRel,
        observe_order()==Ordering::Relaxed,count_order()==Ordering::Acquire,
{}
}
