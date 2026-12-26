// Strong: the last releaser must see all earlier owners' writes, even
// across intervening successful Relaxed clone CAS operations.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;
use core::sync::atomic::Ordering;

verus! {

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
        Ordering::Relaxed
    } else if c.previous == 1 && cfg!(relaxed_control) {
        Ordering::Release
    } else {
        Ordering::AcqRel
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

proof fn last_owner(cuts:Seq<Cut>, i:int, j:int)
    requires chain(cuts,i,j), i < j, decrement(cuts[i]),
        cuts[j].previous == 1, cuts[j].next == 0,
    ensures cuts[j].end.contains(cuts[i].start),
{
    carries(cuts,i,j);
    if cuts[j].end.contains(cuts[j].op.store_message_view) {
        ThreadView::contains_trans(cuts[j].end, cuts[j].op.store_message_view, cuts[i].start);
    }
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
