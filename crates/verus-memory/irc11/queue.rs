// Successful RMW chains at one atomic location in BoxQueue. A release
// carries the caller's view to the last acquire even when intermediate
// RMWs use a weaker ordering. The queue words and raw pointers have
// separate modification orders.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;
use core::sync::atomic::Ordering;

verus! {

struct Rmw<T> {
    before: AtomicPointsTo<T>,
    after: AtomicPointsTo<T>,
    previous: T,
    next: T,
    start: ThreadView,
    end: ThreadView,
    release: ThreadView,
    acquire: ThreadView,
    op: UpdateData,
    order: Ordering,
}

spec fn valid<T>(c:Rmw<T>) -> bool {
    update_success(c.before, c.after, c.start, c.end, c.release, c.acquire,
                    c.previous, c.next, c.order, c.op)
}

spec fn adjacent<T>(a:Rmw<T>, b:Rmw<T>) -> bool {
    &&& a.after == b.before
    &&& a.op.load_timestamp + 1 == b.op.load_timestamp
}

spec fn chain<T>(cuts:Seq<Rmw<T>>, i:int, j:int) -> bool {
    &&& 0 <= i <= j < cuts.len()
    &&& linked(cuts,i,j)
}

#[verifier::opaque]
spec fn linked<T>(cuts:Seq<Rmw<T>>, i:int, j:int) -> bool
    recommends 0 <= i <= j < cuts.len(),
{

    &&& forall |k:int| i <= k <= j ==> valid(#[trigger] cuts[k])
    &&& forall |k:int| i <= k < j ==> adjacent(#[trigger] cuts[k], cuts[k+1])
}

spec fn sends<T>(a:Rmw<T>) -> bool {
    a.order == Ordering::Release || a.order == Ordering::AcqRel
}
spec fn receives<T>(a:Rmw<T>) -> bool {
    a.order == Ordering::Acquire || a.order == Ordering::AcqRel
}

proof fn link<T>(a:Rmw<T>, b:Rmw<T>)
    requires valid(a), valid(b), adjacent(a,b),
    ensures a.next == b.previous,
        b.op.load_message_view == a.op.store_message_view,
{
    let t = a.op.load_timestamp + 1;
    assert(a.after.hist().get(t) == Some((a.next, a.op.store_message_view)));
    assert(b.before.hist().get(t) == Some((b.previous, b.op.load_message_view)));
}

proof fn carries<T>(cuts:Seq<Rmw<T>>, i:int, j:int)
    requires chain(cuts,i,j), sends(cuts[i]),
    ensures cuts[j].op.store_message_view.contains(cuts[i].start),
    decreases j - i,
{
    reveal(linked);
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

proof fn visible<T>(cuts:Seq<Rmw<T>>, i:int, j:int)
    requires chain(cuts,i,j), i < j, sends(cuts[i]), receives(cuts[j]),
    ensures cuts[j].end.contains(cuts[i].start),
{
    reveal(linked);
    carries(cuts,i,j);
    ThreadView::contains_trans(cuts[j].end, cuts[j].op.store_message_view, cuts[i].start);
}

// The next owner sees the prior destructive exchange after claiming
// its slot. Other slots can update the same reservation word in between.
proof fn recycle(mask:Seq<Rmw<u8>>, release:int, reserve:int, emptied:ThreadView)
    requires chain(mask,release,reserve), release < reserve,
        mask[release].order == Ordering::Release,
        mask[reserve].order == (if cfg!(relaxed_control) {
            Ordering::Relaxed
        } else { Ordering::Acquire }),
        mask[release].start.contains(emptied),
    ensures mask[reserve].end.contains(emptied),
{
    if receives(mask[reserve]) {
        visible(mask,release,reserve);
        ThreadView::contains_trans(mask[reserve].end, mask[release].start, emptied);
    }
}

// The owner that claims a published ticket sees its producer's initial
// payload view after any number of unrelated FIFO RMWs.
proof fn published(fifo:Seq<Rmw<u64>>, append:int, remove:int, initialized:ThreadView)
    requires chain(fifo,append,remove), append < remove,
        fifo[append].order == Ordering::AcqRel,
        fifo[remove].order == Ordering::AcqRel,
        fifo[append].start.contains(initialized),
    ensures fifo[remove].end.contains(initialized),
{
    visible(fifo,append,remove);
    ThreadView::contains_trans(fifo[remove].end, fifo[append].start, initialized);
}

// Two adjacent pointer exchanges in one cell preserve the exact pointer
// and its initialization view. Raw pointer identity includes provenance.
proof fn pointer<T>(put:Rmw<*mut T>, take:Rmw<*mut T>, initialized:ThreadView)
    requires valid(put), valid(take), adjacent(put,take),
        put.order == Ordering::AcqRel, take.order == Ordering::AcqRel,
        put.start.contains(initialized),
    ensures take.previous == put.next, take.end.contains(initialized),
{
    link(put,take);
    reveal(linked);
    let cuts = seq![put,take];
    assert(chain(cuts,0,1));
    visible(cuts,0,1);
    ThreadView::contains_trans(take.end, put.start, initialized);
}

// The same cell can be reused even when the allocator gives the new
// payload the same address as a previous value. History adjacency, not
// address inequality, connects each destructive exchange to a producer.
proof fn reused_cell<T>(
    old_take:Rmw<*mut T>, put:Rmw<*mut T>, take:Rmw<*mut T>,
    mask:Seq<Rmw<u8>>, release:int, reserve:int,
    fifo:Seq<Rmw<u64>>, append:int, remove:int,
    empty:*mut T, initialized:ThreadView,
)
    requires
        valid(old_take), valid(put), valid(take),
        adjacent(old_take,put), adjacent(put,take),
        old_take.next == empty, take.next == empty,
        put.order == Ordering::AcqRel, take.order == Ordering::AcqRel,
        put.start.contains(initialized),
        chain(mask,release,reserve), release < reserve,
        mask[release].order == Ordering::Release,
        mask[reserve].order == (if cfg!(relaxed_control) {
            Ordering::Relaxed
        } else { Ordering::Acquire }),
        mask[release].start.contains(old_take.end),
        put.start.contains(mask[reserve].end),
        chain(fifo,append,remove), append < remove,
        fifo[append].order == Ordering::AcqRel,
        fifo[remove].order == Ordering::AcqRel,
        fifo[append].start.contains(put.end),
        take.start.contains(fifo[remove].end),
    ensures
        put.previous == empty, take.previous == put.next,
        put.start.contains(old_take.end),
        take.start.contains(put.end), take.end.contains(initialized),
{
    recycle(mask,release,reserve,old_take.end);
    ThreadView::contains_trans(put.start, mask[reserve].end, old_take.end);
    link(old_take,put);
    published(fifo,append,remove,put.end);
    ThreadView::contains_trans(take.start, fifo[remove].end, put.end);
    pointer(put,take,initialized);
}
}
fn main() {}
