// Connect the weak disconnection CAS to the same completion history
// used by the physical payload proof. No OS completion is fabricated.
include!("file_reply.rs");
#[path = "../../ritsu/src/ring_steps.rs"]
mod ring_steps;
pub(crate) use ring_steps::{advance_marker, after_drain, backup_step, can_fence, claim_completion, consumed_prefix, data_index, data_tag, Marker, marker_state, replacement_due, stage_one, withdraw, witnessed};
include!("../../ritsu/proofs/support/completions.rs");

include!("../../ritsu/proofs/support/flight.rs");

verus! {
fn scan_loan<T>(right:FlightRight<T>,n:usize,pending:usize,id:u64,armed:bool,events:Vec<(u64,i32)>,
    Ghost(value):Ghost<T>)->(out:Result<T,FlightRight<T>>)
    requires size_of::<T>()>0,holds(right,value), id<u64::MAX, id%256<n<=256,
        id%256<consumed_prefix_spec(n,pending),
    ensures out.is_ok() <==> terminal(events@,id,pending,armed),
        match out {Ok(v)=>v==value,Err(r)=>r==right && holds(r,value)},
{
    let tag=if cfg!(spurious_drain_control) {true} else {armed};
    match drain_history(right,n,pending,id,tag,events) {
        Ok(loan)=>Ok(release_payload(loan,Ghost(value))),
        Err(retained)=>Err(retained),
    }
}

// The owner already cut off submissions. A gate failure cannot turn a
// consumed slot back into an unentered tail or an observed completion.
fn disconnect<T>(a:&PAtomicWeakU8,right:FlightRight<T>,Ghost(value):Ghost<T>,n:usize,pending:usize,epoch:u64,index:usize,
    queued:bool,scans:Vec<Pass>,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>)->(out:Result<T,FlightRight<T>>)
    requires size_of::<T>()>0,holds(right,value),a.loc()==old(p).loc(),installed(*old(p),old(v)@,base,1u8),
        epoch<u64::MAX/256,index<n<=256,index<consumed_prefix_spec(n,pending),
    ensures match out {
        Ok(returned)=>returned==value && frontier(*final(p),base,base+2,4u8)
            && delivered(scans@,(epoch*256+index) as u64,pending,queued),
        Err(held)=>held==right && holds(held,value) && (*final(p)==*old(p) ||
            (frontier(*final(p),base,base+2,4u8) && !delivered(scans@,(epoch*256+index) as u64,pending,queued))),
    },
{
    let id=data_tag(epoch,index).unwrap();
    assert(id%256==index) by(nonlinear_arith) requires id==epoch*256+index,index<256;
    let (seen,_,Ghost(ld))=a.load(READ_GATE,Tracked(&mut *v),Tracked(&*p));
    assert(p.hist().contains_timestamp(ld.timestamp));
    assert(ld.timestamp==base+1);
    let lost=attempt(a,seen,Action::Lose,Tracked(p),Tracked(v),Ghost(base),Ghost(base+1),Ghost(1u8));
    if lost!=Ok(true) {return Err(right);}
    resume_scans(right,n,pending,id,queued,scans,Ghost(value))
}
}

// A finite input stack, with the earliest pass at the end. Each pass
// records the SQ depth before CQ processing. Later arms never validate older CQEs.
type Pass=(usize,Vec<(u64,i32)>);
verus! {
spec fn state(scans:Seq<Pass>,i:int,queued:bool)->Marker
    decreases scans.len()-i,
{
    if i<0 || i>=scans.len() {
        if queued {Marker::Queued} else {Marker::Absent}
    } else {
        match state(scans,i+1,queued) {
            Marker::Queued=>if scans[i].0==0 {Marker::Armed}
                else if scans[i].0==1 {Marker::Queued} else {Marker::Absent},
            other=>other,
        }
    }
}

spec fn delivered(scans:Seq<Pass>,id:u64,pending:usize,queued:bool)->bool {
    exists|i:int| 0<=i<scans.len() &&
        terminal((#[trigger] scans[i]).1@,id,pending,state(scans,i,queued)==Marker::Armed)
}

fn resume_scans<T>(right:FlightRight<T>,n:usize,pending:usize,id:u64,queued:bool,scans:Vec<Pass>,
    Ghost(value):Ghost<T>)->(out:Result<T,FlightRight<T>>)
    requires size_of::<T>()>0,holds(right,value),id<u64::MAX,id%256<n<=256,
        id%256<consumed_prefix_spec(n,pending),
    ensures out.is_ok() <==> delivered(scans@,id,pending,queued),
        match out {Ok(v)=>v==value,Err(r)=>r==right && holds(r,value)},
{
    let ghost initial=scans@;
    let mut passes=scans;
    let mut held=right;
    let mut marker=if queued {Marker::Queued} else {Marker::Absent};
    while passes.len()!=0
        invariant size_of::<T>()>0,initial==scans@,held==right,holds(held,value),id<u64::MAX,id%256<n<=256,
            id%256<consumed_prefix_spec(n,pending),
            marker==state(initial,passes.len() as int,queued),
            passes.len()<=initial.len(),passes@==initial.take(passes.len() as int),
            forall|i:int| passes.len()<=i<initial.len() ==>
                !terminal((#[trigger] initial[i]).1@,id,pending,state(initial,i,queued)==Marker::Armed),
        decreases passes.len(),
    {
        let (depth,events)=passes.pop().unwrap();
        let ghost k=passes.len() as int;
        assert(initial[k]==(depth,events));
        assert(passes@ =~= initial.take(k));
        marker=marker_state(marker,depth);
        assert(marker==state(initial,k,queued));
        let armed=matches!(marker,Marker::Armed);
        let observed=if cfg!(early_arm_control) {true} else {armed};
        match scan_loan(held,n,pending,id,observed,events,Ghost(value)) {
            Ok(v)=>{
                assert(terminal(initial[k].1@,id,pending,state(initial,k,queued)==Marker::Armed));
                assert(delivered(initial,id,pending,queued));
                return Ok(v);
            }
            Err(r)=>held=r,
        }
    }
    Err(held)
}
}

verus! {
// Nonempty transfer with one potential kernel image. The Vec supplies
// the initialized extent for the shared route. The raw allocation is
// the physical witness, independent of Vec's internal representation.
fn frozen_request<const N:usize>(a:&PAtomicWeakU8,bytes:Vec<u8>,image:[u8;N],write:bool,
    n:usize,pending:usize,epoch:u64,index:usize,queued:bool,scans:Vec<Pass>,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>)->(out:Result<[u8;N],FlightRight<[u8;N]>>)
    requires size_of::<[u8;N]>()>0,bytes.len()==N,N>0,
        a.loc()==old(p).loc(),offered(*old(p),base,0u8),
        epoch<u64::MAX/256,index<n<=256,index<consumed_prefix_spec(n,pending),
    ensures ({
        let after=if write {bytes@} else {image@};
        match out {
            Ok(data)=>data@==after && frontier(*final(p),base,base+2,4u8)
                && delivered(scans@,(epoch*256+index) as u64,pending,queued),
            Err(r)=>r.bytes@.is_init() && holds(r,r.bytes@.value()) &&
                if *final(p)==*old(p) {r.bytes@.value()@==bytes@}
                else {r.bytes@.value()@==after && (frontier(*final(p),base,base+1,1u8) ||
                    (frontier(*final(p),base,base+2,4u8) &&
                    !delivered(scans@,(epoch*256+index) as u64,pending,queued)))},
        }
    }),
{
    let mut original=[0u8;N];
    let mut i=0usize;
    while i<N
        invariant i<=N,bytes.len()==N,
            forall|j:int|0<=j<i ==> #[trigger] original@[j]==bytes@[j],
        decreases N-i,
    {
        original[i]=bytes[i];
        i+=1;
    }
    assert(original@ =~= bytes@);
    let owner=allocate_payload(original);
    let mut right=match admit(a,(bytes,owner),write,Tracked(&mut *p),Tracked(&mut *v),Ghost(base),Ghost(0u8)) {
        Err(held)=>return Err(held.1),
        Ok(Transfer::Read(pair,_)) | Ok(Transfer::Write(pair))=>pair.1,
        Ok(Transfer::Empty(b)) | Ok(Transfer::Cancelled(b))=>{assert(false);return Err(b.1);}
    };
    if !write || cfg!(mutate_write_control) {
        ptr_mut_write(right.data,Tracked(right.bytes.borrow_mut()),image);
    }
    let ghost value=if write {original} else {image};
    assert(holds(right,value));
    let result=disconnect(a,right,Ghost(value),n,pending,epoch,index,queued,scans,Tracked(&mut *p),Tracked(v),Ghost(base));
    assert(!old(p).hist().contains_timestamp(base+1));
    assert(p.hist().contains_timestamp(base+1));
    assert(*p!=*old(p));
    result
}
}
