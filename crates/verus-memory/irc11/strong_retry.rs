// Verify production retry decisions at the actual Err observation.
// The pinned wrapper's failure-value argument is deliberately unused.
include!("retry.rs");
use vstd::thread_view::ViewSeen;
include!("../proofs/support/failed_load.rs");
include!("../src/strong_steps.rs");
include!("../src/strong_orders.rs");
include!("../src/commit.rs");
macro_rules! retain_order {
    ($retain:ident,$release:ident,$observe:ident,$read:ident) => {
        verus! {
            const READ:Ordering=Ordering::$observe;
            spec fn observe()->Ordering {Ordering::$observe}
        }
    };
}
strong_orders!(retain_order);
macro_rules! checked {
    (fn retained($n:ident:usize)->Option<usize> $body:block $unused:item) => {
        verus! {
            fn retained($n:usize)->(out:Option<usize>)
                ensures out.is_some()==(0<$n<usize::MAX),
                    out.is_some() ==> out.unwrap()==$n+1,
            $body
        }
    };
}
strong_steps!(checked);

verus! {
use retry::Attempt;
fn miss(mut previous:usize,actual:usize,Ghost(a):Ghost<Attempt<usize>>)->(out:usize)
    requires retry::missed(a),a.order==observe(),previous==a.expected,actual==a.actual,
        0<previous<usize::MAX,
    ensures out==a.actual,out!=a.expected,a.post==a.points,
{
    let failure:Result<usize,usize>=Err(actual);
    let result=retain_attempt!(previous,_next,failure);
    let copied=refresh_word!(previous,result.unwrap());
    assert(copied.is_none());
    previous
}

// Strong clones can retry only while the count is changing. The first
// miss advances beyond the value read by the initial Relaxed load.
spec fn initial(a:Attempt<usize>,points:AtomicPointsTo<usize>,before:ThreadView,
    loaded:ThreadView,acquire:ThreadView,time:nat,msg:ThreadView)->bool {
    &&& a.points.loc()==points.loc()
    &&& load_relaxed(points,before,loaded,acquire,a.expected,time,msg)
    &&& a.points.hist().get(time)==Some((a.expected,msg))
    &&& a.start.contains(loaded)
}
proof fn progress(xs:Seq<Attempt<usize>>,points:AtomicPointsTo<usize>,before:ThreadView,
    loaded:ThreadView,acquire:ThreadView,time:nat,msg:ThreadView,last:nat)
    requires xs.len()>0,retry::losses(xs,0,xs.len()-1),
        initial(xs[0],points,before,loaded,acquire,time,msg),
        forall|i:int|0<=i<xs.len() ==> #[trigger] xs[i].order==observe(),
        xs.last().points.hist().is_max_timestamp(last),
    ensures xs.len()<=last-time,xs.last().end.contains(loaded),
        xs.last().post==xs.last().points,
{
    let a=xs[0];
    a.points.get_timestamp_loc(points,loaded);
    a.points.get_timestamp_monotonic(a.start,loaded);
    assert(a.op.load_timestamp>time);
    retry::bounded(xs,0,xs.len()-1);
    retry::finite(xs,0,xs.len()-1,last);
    ThreadView::contains_trans(xs.last().end,a.start,loaded);
}
}

verus! {
fn won(mut previous:usize,Ghost(c):Ghost<Rmw<usize>>)
    requires valid(c),c.previous==previous,c.next==c.previous+1,c.previous>0,
{
    let success:Result<usize,usize>=Ok(previous);
    let result=retain_attempt!(previous,_next,success);
    let copied=refresh_word!(previous,result.unwrap());
    assert(copied==Some(c.previous));
}
}

verus! {
fn retry_from_load(counter:&PAtomicWeakUsize,expected:usize,Tracked(p):Tracked<&AtomicPointsTo<usize>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:(Option<usize>,Ghost<Attempt<usize>>))
    requires counter.loc()==p.loc(),0<expected<usize::MAX,
    ensures ({
        let a=out.1@;
        &&& a.expected==expected && a.order==observe() && a.points==*p && a.post==*p
        &&& a.start==old(vs)@ && a.end==final(vs)@
        &&& load_relaxed(a.points,a.start,a.end,a.acquire,a.actual,a.op.load_timestamp,a.op.load_message_view)
        &&& p.hist().get(a.op.load_timestamp)==Some((a.actual,a.op.load_message_view))
        &&& match out.0 {
            None=>a.actual==expected,
            Some(n)=>n==a.actual && retry::missed(a)
                && !update_fail(a.points,a.post,a.start,a.end,a.acquire,expected,a.order,a.op),
        }
    }),
{
    let (actual,Tracked(acq),Ghost(ld))=counter.load(READ,Tracked(&mut *vs),Tracked(p));
    let ghost a=read_cut(*p,expected,actual,old(vs)@,vs@,acq@,ld,READ);
    if actual==expected {return (None,Ghost(a));}
    assert(retry::missed(a));
    proof {excludes_expected(a);}
    let next=miss(expected,actual,Ghost(a));
    (Some(next),Ghost(a))
}
}

verus! {
// Fixed-history executable projection of the failure side. A matching
// image may still be stale. The caller must attempt the real CAS.
fn read_until_match(counter:&PAtomicWeakUsize,Tracked(p):Tracked<&AtomicPointsTo<usize>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(last):Ghost<nat>)
    ->(out:(usize,Ghost<nat>,Ghost<nat>,Ghost<nat>))
    requires counter.loc()==p.loc(),p.hist().is_max_timestamp(last),
    ensures out.1@+out.3@<=out.2@<=last,p.hist().contains_timestamp(out.1@),
        p.get_timestamp(old(vs)@).is_some() ==> p.get_timestamp(old(vs)@).unwrap()<=out.1@,
        p.hist().get(out.2@).is_some(),p.hist().get(out.2@).unwrap().0==out.0,
        p.get_timestamp(final(vs)@).is_some(),p.get_timestamp(final(vs)@).unwrap()>=out.2@,
        final(vs)@.contains(old(vs)@),
{
    let (mut current,_,Ghost(ld))=counter.load(READ,Tracked(&mut *vs),Tracked(p));
    let ghost first=ld.timestamp;
    let ghost mut at=first;
    let ghost mut misses=0nat;
    assert(p.hist().contains_timestamp(at));
    while current>0 && current<usize::MAX
        invariant
            counter.loc()==p.loc(),p.hist().is_max_timestamp(last),
            first+misses<=at<=last,p.hist().contains_timestamp(first),
            p.get_timestamp(old(vs)@).is_some() ==> p.get_timestamp(old(vs)@).unwrap()<=first,
            p.hist().get(at).is_some(),p.hist().get(at).unwrap().0==current,
            p.get_timestamp(vs@).is_some(),p.get_timestamp(vs@).unwrap()>=at,
            vs@.contains(old(vs)@),
        decreases last-at,
    {
        let ghost prior=vs@;
        let (next,Ghost(a))=retry_from_load(counter,current,Tracked(p),Tracked(&mut *vs));
        proof {
            ThreadView::contains_trans(vs@,prior,old(vs)@);
            assert(p.hist().contains_timestamp(a.op.load_timestamp));
            assert(a.op.load_timestamp>=at);
        }
        match next {
            None=>return (current,Ghost(first),Ghost(a.op.load_timestamp),Ghost(misses)),
            Some(n)=>{
                assert(a.op.load_timestamp>at);
                current=n;
                proof {at=a.op.load_timestamp; misses=misses+1;}
            },
        }
    }
    (current,Ghost(first),Ghost(at),Ghost(misses))
}
}
