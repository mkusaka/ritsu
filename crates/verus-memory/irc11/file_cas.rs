#[path="../../ritsu/proofs/files.rs"]
mod files;
// One attempt by an owner or cancelling observer. The candidate may be
// stale. A miss retains the current history, without attributing a
// message to the returned byte using the wrapper's failure relation.
include!("file_gate.rs");
include!("../proofs/support/history_dense.rs");
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};
macro_rules! actual_orders {
    ($load:ident,$success:ident,$failure:ident) => {
        verus! {
            const READ_GATE:Ordering=Ordering::$load;
            const WRITE:Ordering=Ordering::$success;
            const FAIL:Ordering=Ordering::$failure;
        }
    };
}
gate_orders!(actual_orders);

verus! {
fn attempt(a:&PAtomicWeakU8,mut candidate:u8,action:Action,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(current):Ghost<u8>)
    ->(out:Result<bool,u8>)
    requires a.loc()==old(p).loc(),frontier(*old(p),base,last,current),
    ensures a.loc()==final(p).loc(),
        match out {
            Ok(false)=>target(candidate,action).is_none() && *final(p)==*old(p) && final(v)@==old(v)@,
            Err(actual)=>actual!=candidate && *final(p)==*old(p) && target(candidate,action).is_some(),
            Ok(true)=>{
                let next=target(current,action);
                &&& candidate==current && next.is_some() && current<next.unwrap()<=4
                &&& frontier(*final(p),base,last+1,next.unwrap())
                &&& final(p).get_timestamp(final(v)@).is_some()
                &&& final(p).get_timestamp(final(v)@).unwrap()>=last+1
                &&& final(v)@.contains(old(p).hist().get(last).unwrap().1)
                &&& final(p).hist().get(last+1).unwrap().1.contains(old(v)@)
            },
        },
{
    let Some(next)=transition(candidate,action) else {return Ok(false);};
    let tracked rel=ReleaseViewSeen::new();
    let change=if cfg!(unchanged_gate_control) {candidate} else {next};
    let (cas,Tracked(acq),Ghost(op))=a.compare_exchange(candidate,change,WRITE,FAIL,
        Tracked(&mut *v),Tracked(rel),Tracked(&mut *p));
    if !retry_phase(&mut candidate,cas) {return Err(candidate);}
    let ghost c=Rmw{before:*old(p),after:*p,start:old(v)@,end:v@,release:rel@,
        acquire:acq@,previous:candidate,next:change,op,order:WRITE};
    proof {
        extend(c,base,last,current);
        let mid=op.intermediate_thread_view;
        ThreadView::contains_strict_contains(c.end,mid);
        ThreadView::contains_trans(c.end,mid,c.start);
        ThreadView::contains_trans(op.store_message_view,c.end,c.start);
        ThreadView::contains_strict_contains(op.store_message_view,op.load_message_view);
        ThreadView::contains_trans(c.end,op.store_message_view,op.load_message_view);
        assert(frontier(*p,base,last+1,next));
    }
    Ok(true)
}
}

use files::{Transfer,route_buffer};

verus! {
// One driver owns the request. The observer can only cancel. At this
// cut there has been either no update or one successful cancellation.
spec fn offered(p:AtomicPointsTo<u8>,base:nat,current:u8)->bool {
    &&& current==0 || current==2
    &&& frontier(p,base,if current==0 {base} else {base+1},current)
    &&& p.hist().get(base).unwrap().0==0
}

fn admit<T>(a:&PAtomicWeakU8,buffer:(Vec<u8>,T),write:bool,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(current):Ghost<u8>)
    ->(out:Result<Transfer<(Vec<u8>,T)>,(Vec<u8>,T)>)
    requires a.loc()==old(p).loc(),offered(*old(p),base,current),
    ensures a.loc()==final(p).loc(),
        match out {
            Err(retained)=>retained==buffer && *final(p)==*old(p),
            Ok(path)=> {
                &&& frontier(*final(p),base,base+1,if current==0 {1u8} else {2u8})
                &&& final(p).get_timestamp(final(v)@).is_some()
                &&& final(p).get_timestamp(final(v)@).unwrap()>=base+1
                &&& match path {
                    Transfer::Cancelled(b)=>current==2 && b==buffer && *final(p)==*old(p),
                    Transfer::Empty(b)=>current==0 && b==buffer && b.0.len()==0,
                    Transfer::Read(b,n)=>current==0 && !write && b==buffer && n==b.0.len() && n>0,
                    Transfer::Write(b)=>current==0 && write && b==buffer && b.0.len()>0,
                }
            },
        },
{
    let (seen,_,Ghost(ld))=a.load(READ_GATE,Tracked(&mut *v),Tracked(&*p));
    let ghost last=if current==0 {base} else {base+1};
    assert(p.hist().contains_timestamp(ld.timestamp));
    assert(base<=ld.timestamp<=last);
    assert(seen==0 || (current==2 && seen==2));
    match attempt(a,seen,Action::Start,Tracked(p),Tracked(v),Ghost(base),Ghost(last),Ghost(current)) {
        Err(_)=>Err(buffer),
        Ok(started)=>Ok(route_buffer(started,write,buffer)),
    }
}
}

verus! {
// Interpret the failed strong-CAS result at the actual observation,
// separately from the executable wrapper. The only interfering actor
// on a queued request is the cancelling observer.
proof fn cancelled_on_miss(p:AtomicPointsTo<u8>,base:nat,current:u8,actual:u8,
    start:ThreadView,end:ThreadView,acq:ThreadView,op:UpdateData)
    requires offered(p,base,current),actual!=0,
        update_fail(p,p,start,end,acq,actual,lost_order(),op),
    ensures actual==2 && current==2,op.load_timestamp==base+1,
        target(actual,Action::Start).is_none(),
        end.contains(p.hist().get(base+1).unwrap().1),
{
    assert(p.hist().contains_timestamp(op.load_timestamp));
    assert(op.load_timestamp!=base);
    assert(op.load_timestamp==base+1);
}

// Accepted, cancelled and zero-byte dispatches all enter a phase
// from which no observer can start or cancel the request again.
fn dispatch_once<T>(a:&PAtomicWeakU8,buffer:(Vec<u8>,T),write:bool,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(current):Ghost<u8>)
    ->(out:Result<Transfer<(Vec<u8>,T)>,(Vec<u8>,T)>)
    requires a.loc()==old(p).loc(),offered(*old(p),base,current),
    ensures a.loc()==final(p).loc(),
        match out {
            Err(b)=>b==buffer && *old(p)==*final(p),
            Ok(path)=>{
                let phase=final(p).hist().get(base+1).unwrap().0;
                &&& target(phase,Action::Start).is_none()
                &&& target(phase,Action::Cancel).is_none()
                &&& target(phase,Action::Finish)==Some(3u8)
                &&& target(phase,Action::Lose)==Some(4u8)
                &&& match path {
                    Transfer::Cancelled(b)=>b==buffer && phase==2,
                    Transfer::Empty(b)=>b==buffer && phase==1 && b.0.len()==0,
                    Transfer::Read(b,n)=>b==buffer && phase==1 && n==b.0.len() && n>0 && !write,
                    Transfer::Write(b)=>b==buffer && phase==1 && b.0.len()>0 && write,
                }
            }
        },
{
    admit(a,buffer,write,Tracked(p),Tracked(v),Ghost(base),Ghost(current))
}
}
