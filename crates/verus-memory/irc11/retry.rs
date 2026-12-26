// Failed strong CAS observations at one atomic location. Work directly
// with update_fail on the value returned by Err, not an executable
// wrapper that supplies the expected value to this relation.
include!("queue.rs");
mod retry {
use super::*;
verus! {
pub(super) struct Attempt<T> {
    pub(super) points: AtomicPointsTo<T>,
    pub(super) post: AtomicPointsTo<T>,
    pub(super) start: ThreadView,
    pub(super) end: ThreadView,
    pub(super) acquire: ThreadView,
    pub(super) expected: T,
    pub(super) actual: T,
    pub(super) op: UpdateData,
    pub(super) order:Ordering,
}

pub(super) open spec fn fail_order()->Ordering {
    if cfg!(retry_relaxed_control) {Ordering::Relaxed} else {Ordering::Acquire}
}
pub(super) open spec fn missed<T>(a:Attempt<T>)->bool {
    &&& a.actual!=a.expected
    &&& update_fail(a.points,a.post,a.start,a.end,a.acquire,a.actual,a.order,a.op)
}

// Between failures the history can grow. The preceding observation
// remains recorded at its original timestamp, even when the same
// ticket bytes reappear at a later timestamp.
pub(super) open spec fn refresh<T>(a:Attempt<T>,b:Attempt<T>)->bool {
    &&& a.points.loc()==b.points.loc()
    &&& b.start.contains(a.end)
    &&& b.expected==a.actual
    &&& b.points.hist().get(a.op.load_timestamp)==Some((a.actual,a.op.load_message_view))
}

pub(super) proof fn fresh<T>(a:Attempt<T>,b:Attempt<T>)
    requires missed(a),missed(b),refresh(a,b),
    ensures a.op.load_timestamp<b.op.load_timestamp,
        b.end.contains(a.end),
{
    b.points.get_timestamp_loc(a.points,a.end);
    b.points.get_timestamp_monotonic(b.start,a.end);
    assert(a.op.load_timestamp<=b.op.load_timestamp);
    ThreadView::contains_trans(b.end,b.start,a.end);
}

pub(super) open spec fn losses<T>(xs:Seq<Attempt<T>>,i:int,j:int)->bool {
    &&& 0<=i<=j<xs.len()
    &&& forall|k:int| i<=k<=j ==> missed(#[trigger] xs[k])
    &&& forall|k:int| i<=k<j ==> refresh(#[trigger] xs[k],xs[k+1])
}
pub(super) proof fn bounded<T>(xs:Seq<Attempt<T>>,i:int,j:int)
    requires losses(xs,i,j),
    ensures xs[j].op.load_timestamp>=xs[i].op.load_timestamp+(j-i),
        xs[j].post==xs[j].points,
        xs[j].end.contains(xs[i].start),
    decreases j-i,
{
    if i<j {
        bounded(xs,i,j-1);
        fresh(xs[j-1],xs[j]);
        ThreadView::contains_trans(xs[j].end,xs[j-1].end,xs[i].start);
    }
}

pub(super) proof fn finite<T>(xs:Seq<Attempt<T>>,i:int,j:int,last:nat)
    requires losses(xs,i,j),xs[j].points.hist().is_max_timestamp(last),
    ensures j-i<=last-xs[i].op.load_timestamp,
{
    bounded(xs,i,j);
    assert(xs[j].points.hist().contains_timestamp(xs[j].op.load_timestamp));
}

// Direct observation of a single winner. The client supplies its
// ordering and the observed value carried by the failure branch.
pub(super) proof fn observed<T>(winner:Rmw<T>,actual:T,start:ThreadView,end:ThreadView,
    acquire:ThreadView,op:UpdateData,after:AtomicPointsTo<T>)
    requires valid(winner),sends(winner),op.load_timestamp==winner.op.load_timestamp+1,
        update_fail(winner.after,after,start,end,acquire,actual,Ordering::Acquire,op),
    ensures actual==winner.next,after==winner.after,end.contains(winner.start),
{
    reveal(linked);
    let cuts=seq![winner];
    carries(cuts,0,0);
    assert(winner.after.hist().get(op.load_timestamp)==Some((winner.next,winner.op.store_message_view)));
    ThreadView::contains_trans(end,op.load_message_view,winner.start);
}

// The releasing RMW can precede the observed update. A failed acquire
// CAS joins its view and all subsequent retries retain it.
#[verifier::spinoff_prover]
pub(super) proof fn acquired<T>(xs:Seq<Attempt<T>>,i:int,j:int,cuts:Seq<Rmw<T>>,publish:int,observed:int)
    requires losses(xs,i,j),xs[i].order==fail_order(),chain(cuts,publish,observed),sends(cuts[publish]),
        xs[i].points==cuts[observed].after,
        xs[i].op.load_timestamp==cuts[observed].op.load_timestamp+1,
    ensures xs[i].actual==cuts[observed].next,
        xs[j].end.contains(cuts[publish].start),
{
    reveal(linked);
    let c=cuts[observed];
    let a=xs[i];
    carries(cuts,publish,observed);
    assert(c.after.hist().get(a.op.load_timestamp)==Some((c.next,c.op.store_message_view)));
    if fail_order()==Ordering::Acquire {
        ThreadView::contains_trans(a.end,c.op.store_message_view,cuts[publish].start);
        if i<j {
            bounded(xs,i+1,j);
            ThreadView::contains_trans(xs[j].end,xs[i+1].start,a.end);
            ThreadView::contains_trans(xs[j].end,a.end,cuts[publish].start);
        }
    }
}
}

include!("../src/commit.rs");
verus! {
// Take the actual Err word from one modeled failure and run the same
// retry branch as IndexQueue and tickets::Word. A second failed attempt
// must see a later write. The consumed snapshot is never returned.
fn retry_word(mut current:u64,actual:u64,Ghost(a):Ghost<Attempt<u64>>,Ghost(b):Ghost<Attempt<u64>>)
    ->(next:u64)
    requires missed(a),missed(b),current==a.expected,actual==a.actual,
        a.points.loc()==b.points.loc(),b.start.contains(a.end),
        b.points.hist().get(a.op.load_timestamp)==Some((a.actual,a.op.load_message_view)),
        b.actual!=actual,
    ensures next==a.actual,next!=current,
        a.op.load_timestamp<b.op.load_timestamp,
{
    let result:Result<u64,u64>=Err(actual);
    let answer=refresh_word!(current,result);
    assert(answer.is_none());
    proof { fresh(a,Attempt{expected:current,..b}); }
    current
}
}
}
