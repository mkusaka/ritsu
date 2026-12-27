// Relaxed occupancy of the admission wait map. The queue mutex serializes
// writers. A release checks the count without taking this mutex.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;
#[path = "../../ritsu/src/runtime/vacancy_ticket.rs"]
mod vacancy_ticket;
#[path = "worker_returns.rs"]
mod returns;
fn main() {}

verus! {
struct Edit<W> {
    at:nat,
    parked:Map<u64,W>,
    count:AtomicPointsTo<usize>,
    writer:ThreadView,
    after:ThreadView,
    release:ThreadView,
    message:ThreadView,
}

spec fn stored<W>(previous:Edit<W>,e:Edit<W>)->bool {
    &&& e.parked.len()<=usize::MAX
    &&& previous.count.get_timestamp(e.writer)==Some(previous.at)
    &&& store_relaxed(previous.count,e.count,e.writer,e.after,e.release,
        e.parked.len() as usize,e.at,e.message)
}

spec fn chain<W>(q:Seq<Edit<W>>)->bool {
    &&& q.len()>0
    &&& q[0].parked==Map::<u64,W>::empty()
    &&& q[0].count.hist().is_singleton(q[0].at,(0usize,q[0].message))
    &&& forall|i:int|0<i<q.len() ==> #[trigger] stored(q[i-1],q[i])
}

// Plain stores need not occupy consecutive timestamps.
proof fn source<W>(q:Seq<Edit<W>>,n:int,stamp:nat)->(i:int)
    requires chain(q),0<=n<q.len(),q[n].count.hist().contains_timestamp(stamp),
    ensures 0<=i<=n,stamp==q[i].at,stamp<=q[n].at,q[i].parked.len()<=usize::MAX,
        q[n].count.hist().get(stamp)==Some((q[i].parked.len() as usize,q[i].message)),
    decreases n,
{
    let e=q[n];
    if n==0 {
        assert(stamp==q[0].at);
        return 0;
    }
    let previous=q[n-1];
    assert(stored(q[n-1],q[n]));
    let count=e.parked.len() as usize;
    history_insert_contains_timestamp_cases(previous.count.hist(),e.at,count,e.message,stamp);
    if stamp==e.at {
        assert(e.count.hist().get(stamp)==Some((count,e.message)));
        return n;
    }
    let i=source(q,n-1,stamp);
    assert(previous.at<e.at);
    assert(e.count.hist().get(stamp)==previous.count.hist().get(stamp));
    i
}

proof fn later<W>(q:Seq<Edit<W>>,i:int,j:int)
    requires chain(q),0<=i<j<q.len(),
    ensures q[i].at<q[j].at,
    decreases j-i,
{
    if i<j-1 {later(q,i,j-1);}
    assert(stored(q[j-1],q[j]));
}

proof fn read_count<W>(q:Seq<Edit<W>>,n:int,reader:ThreadView,observed:ThreadView,
        acquire:ThreadView,value:usize,load:nat,message:ThreadView)->(i:int)
    requires chain(q),0<=n<q.len(),
        load_relaxed(q[n].count,reader,observed,acquire,value,load,message),
    ensures 0<=i<=n,q[i].at==load,value==q[i].parked.len(),message==q[i].message,
        value==0 ==> q[i].parked==Map::<u64,W>::empty(),
        cfg!(only_two_counts_control) ==> n<=i+1,
        forall|k:int|0<=k<=n && q[n].count.get_timestamp(reader)==Some((#[trigger] q[k]).at) ==> k<=i,
{
    assert(q[n].count.hist().contains_timestamp(load));
    let i=source(q,n,load);
    assert(value==q[i].parked.len());
    if value==0 {assert(q[i].parked =~= Map::<u64,W>::empty());}
    assert forall|k:int|0<=k<=n && q[n].count.get_timestamp(reader)==Some((#[trigger] q[k]).at)
        implies k<=i by {
        if i<k {
            later(q,i,k);
            assert(q[k].at<=load);
        }
    }
    i
}
}

// A zero after a registration must be explained by a transition
// that removed the ticket. Rearms before that last removal are allowed.
verus! {
spec fn gone<W>(q:Seq<Edit<W>>,start:int,last:int,id:u64,cut:int)->bool {
    &&& start<cut<=last
    &&& q[cut-1].parked.contains_key(id)
    &&& forall|k:int|cut<=k<=last ==> !(#[trigger] q[k].parked.contains_key(id))
}

proof fn last_departure<W>(q:Seq<Edit<W>>,start:int,last:int,id:u64)->(cut:int)
    requires 0<=start<=last<q.len(),q[start].parked.contains_key(id),
        !q[last].parked.contains_key(id),
    ensures gone(q,start,last,id,cut),
    decreases last-start,
{
    assert(start<last);
    if q[last-1].parked.contains_key(id) {
        assert forall|k:int|last<=k<=last implies !(#[trigger] q[k].parked.contains_key(id)) by {
            assert(k==last);
        }
        return last;
    }
    let cut=last_departure(q,start,last-1,id);
    assert forall|k:int|cut<=k<=last implies !(#[trigger] q[k].parked.contains_key(id)) by {
        if k<last {assert(!q[k].parked.contains_key(id));}
    }
    cut
}

spec fn zero_source<W>(q:Seq<Edit<W>>,start:int,n:int,id:u64,load:nat,last:int,cut:int)->bool {
    &&& start<last<=n && q[last].at==load
    &&& q[last].parked==Map::<u64,W>::empty()
    &&& gone(q,start,last,id,cut)
}
}

// Use the actual ticket assignment at the insertion history cut. A read
// of zero while this binding survives has to precede that insertion.
verus! {
spec fn assigned(ticket:Option<u64>,next:u64)->u64 {
    match ticket {Some(id)=>id,None=>(next+1) as u64}
}

#[verifier::spinoff_prover]
fn register_cut<W>(next:&mut u64,ticket:&mut Option<u64>,Ghost(wake):Ghost<W>,
        Ghost(q):Ghost<Seq<Edit<W>>>,Ghost(i):Ghost<int>,Ghost(n):Ghost<int>,
        Ghost(reader):Ghost<ThreadView>,Ghost(seen):Ghost<ThreadView>,Ghost(acquire):Ghost<ThreadView>,
        Ghost(load):Ghost<nat>,Ghost(message):Ghost<ThreadView>)->(id:u64)
    requires old(ticket).is_none() ==> *old(next) < u64::MAX,
        chain(q),0<i<=n<q.len(),
        q[i].parked==q[i-1].parked.insert(assigned(*old(ticket),*old(next)),wake),
        load_relaxed(q[n].count,reader,seen,acquire,0usize,load,message),
    ensures *final(ticket)==Some(id),id==assigned(*old(ticket),*old(next)),
        q[i].parked.contains_pair(id,wake),
        load<q[i].at || (exists|last:int,cut:int| #[trigger] zero_source(q,i,n,id,load,last,cut)),
        cfg!(always_stale_zero_control) ==> load<q[i].at,
        (forall|k:int|i<k<=n ==> #[trigger] q[k].parked.contains_key(id)) ==> load<q[i].at,
{
    let ghost key=assigned(*ticket,*next);
    let id=vacancy_ticket::assign(next,ticket);
    proof {
        assert(id==key);
        assert(q[i].parked.contains_key(key));
        let k=read_count(q,n,reader,seen,acquire,0usize,load,message);
        if i<=k {
            assert(!q[k].parked.contains_key(id));
            assert(i<k);
            let cut=last_departure(q,i,k,id);
            assert(zero_source(q,i,n,id,load,k,cut));
            assert(!(forall|j:int|i<j<=n ==> #[trigger] q[j].parked.contains_key(id)));
        } else {later(q,k,i);}
    }
    id
}
}

// The weak model supplies the timestamps at both locations. The order
// constraints between the enclosing SeqCst fences remain a premise.
verus! {
spec fn ordered(waiter:nat,publisher:nat,seen_waiters:nat,registered:nat,
        seen_returns:nat,posted:nat)->bool {
    &&& waiter!=publisher
    &&& seen_waiters<registered ==> publisher<waiter
    &&& !cfg!(skip_scan_fence_control) && seen_returns<posted ==> waiter<publisher
}

#[verifier::spinoff_prover]
fn scan_after_registration<W>(next:&mut u64,ticket:&mut Option<u64>,total:usize,selected:usize,
        prior_rounds:usize,cap:usize,
        Ghost(wake):Ghost<W>,
        Ghost(q):Ghost<Seq<Edit<W>>>,Ghost(i):Ghost<int>,Ghost(n):Ghost<int>,
        Ghost(reader):Ghost<ThreadView>,Ghost(seen):Ghost<ThreadView>,Ghost(acquire):Ghost<ThreadView>,
        Ghost(load):Ghost<nat>,Ghost(message):Ghost<ThreadView>,
        Ghost(waiter):Ghost<nat>,Ghost(publisher):Ghost<nat>)
        ->(out:(usize,Ghost<nat>,Ghost<nat>,usize,bool))
    requires 0<selected<=total<=cap,old(ticket).is_none() ==> *old(next) < u64::MAX,
        chain(q),0<i<=n<q.len(),
        q[i].parked==q[i-1].parked.insert(assigned(*old(ticket),*old(next)),wake),
        load_relaxed(q[n].count,reader,seen,acquire,0usize,load,message),
        forall|k:int|i<k<=n ==> #[trigger] q[k].parked.contains_key(assigned(*old(ticket),*old(next))),
    ensures final(ticket).is_some(),load<q[i].at,
        ordered(waiter,publisher,load,q[i].at,out.1@,out.2@) ==> returns::math::credited_cut(
            cap,total,selected,out.0,out.1@,out.2@,out.3,out.4),
{
    let ghost key=assigned(*ticket,*next);
    let id=register_cut(next,ticket,Ghost(wake),Ghost(q),Ghost(i),Ghost(n),
        Ghost(reader),Ghost(seen),Ghost(acquire),Ghost(load),Ghost(message));
    assert(id==key);
    assert(load<q[i].at);
    let sample=returns::publication_sample(total,selected,prior_rounds,cap,false);
    sample
}
}
