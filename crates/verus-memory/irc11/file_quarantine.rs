// Connect the weak disconnection CAS to the same completion history
// used by the physical payload proof. No OS completion is fabricated.
include!("file_reply.rs");
include!("../../ritsu/src/ring_steps.rs");
include!("../../ritsu/proofs/support/completions.rs");

verus! {
struct Loan<T> {
    ptr:PPtr<T>,
    perm:Tracked<vstd::simple_pptr::PointsTo<T>>,
}

spec fn live<T>(r:Loan<T>,v:T)->bool {
    &&& r.perm@.pptr()==r.ptr
    &&& r.perm@.is_init()
    &&& r.perm@.value()==v
}

fn scan_loan<T>(right:Loan<T>,n:usize,pending:usize,id:u64,armed:bool,events:Vec<(u64,i32)>,
    Ghost(value):Ghost<T>)->(out:Result<T,Loan<T>>)
    requires live(right,value), id<u64::MAX, id%256<n<=256,
        id%256<consumed_prefix_spec(n,pending),
    ensures out.is_ok() <==> terminal(events@,id,pending,armed),
        match out {Ok(v)=>v==value,Err(r)=>r==right && live(r,value)},
{
    let tag=if cfg!(spurious_drain_control) {true} else {armed};
    match drain_history(right,n,pending,id,tag,events) {
        Ok(loan)=>Ok(loan.ptr.into_inner(loan.perm)),
        Err(retained)=>Err(retained),
    }
}

// The owner already cut off submissions. A gate failure cannot turn a
// consumed slot back into an unentered tail or an observed completion.
fn disconnect<T>(a:&PAtomicWeakU8,value:T,n:usize,pending:usize,epoch:u64,index:usize,
    armed:bool,events:Vec<(u64,i32)>,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>)->(out:Result<T,Loan<T>>)
    requires a.loc()==old(p).loc(),installed(*old(p),old(v)@,base,1u8),
        epoch<u64::MAX/256,index<n<=256,index<consumed_prefix_spec(n,pending),
    ensures match out {
        Ok(returned)=>returned==value && frontier(*final(p),base,base+2,4u8)
            && terminal(events@,(epoch*256+index) as u64,pending,armed),
        Err(held)=>live(held,value) && (*final(p)==*old(p) ||
            (frontier(*final(p),base,base+2,4u8) && !terminal(events@,(epoch*256+index) as u64,pending,armed))),
    },
{
    let id=data_tag(epoch,index).unwrap();
    assert(id%256==index) by(nonlinear_arith) requires id==epoch*256+index,index<256;
    let (ptr,Tracked(perm))=PPtr::new(value);
    let right=Loan{ptr,perm:Tracked(perm)};
    let (seen,_,Ghost(ld))=a.load(READ_GATE,Tracked(&mut *v),Tracked(&*p));
    assert(p.hist().contains_timestamp(ld.timestamp));
    assert(ld.timestamp==base+1);
    let lost=attempt(a,seen,Action::Lose,Tracked(p),Tracked(v),Ghost(base),Ghost(base+1),Ghost(1u8));
    if lost!=Ok(true) {return Err(right);}
    scan_loan(right,n,pending,id,armed,events,Ghost(value))
}
}
