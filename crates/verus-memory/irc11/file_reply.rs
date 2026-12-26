use vstd::simple_pptr::PPtr;
// The single owner returns from the backend with the same gate view
// or a stronger one. Failed terminal CAS is modeled conservatively.
include!("file_cas.rs");
type Buffer<T>=(Vec<u8>,T);
type Completion<T>=(Buffer<T>,Result<usize,u8>);

verus! {
spec fn installed(p:AtomicPointsTo<u8>,v:ThreadView,base:nat,phase:u8)->bool {
    &&& phase==1 || phase==2
    &&& frontier(p,base,base+1,phase)
    &&& p.get_timestamp(v).is_some() && p.get_timestamp(v).unwrap()>=base+1
}

fn settle<T>(a:&PAtomicWeakU8,value:Completion<T>,early:bool,late:bool,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(phase):Ghost<u8>)
    ->(out:Result<Result<Completion<T>,Completion<T>>,Completion<T>>)
    requires a.loc()==old(p).loc(),installed(*old(p),old(v)@,base,phase),
    ensures a.loc()==final(p).loc(),
        match out {
            Err(retained)=>retained==value && *final(p)==*old(p),
            Ok(reply)=> {
                &&& frontier(*final(p),base,base+2,3u8)
                &&& final(p).hist().get(base+2).unwrap().1.contains(old(v)@)
                &&& reply==if early || late {Err(value)} else {Ok(value)}
            },
        }
{
    let (seen,_,Ghost(ld))=a.load(READ_GATE,Tracked(&mut *v),Tracked(&*p));
    let ghost loaded=v@;
    assert(p.hist().contains_timestamp(ld.timestamp));
    assert(ld.timestamp==base+1);
    let finished=attempt(a,seen,if cfg!(lose_reply_control) {Action::Lose} else {Action::Finish},Tracked(p),Tracked(v),Ghost(base),Ghost(base+1),Ghost(phase));
    if finished!=Ok(true) {return Err(value);}
    assert(frontier(*p,base,base+2,3u8));
    proof {
        ThreadView::contains_trans(p.hist().get(base+2).unwrap().1,loaded,old(v)@);
    }
    Ok(files::channel::assign(value,early,late))
}

enum ResultPath<T> {
    Retry(Buffer<T>),
    Unpublished(Completion<T>),
    Published(Result<Completion<T>,Completion<T>>),
}

spec fn checked<T>(b:Buffer<T>,returned:Vec<u8>,rc:Result<usize,u8>,phase:u8)->Completion<T> {
    if phase==2 { (b,Err(1u8)) }
    else if b.0.len()==0 { (b,Ok(0usize)) }
    else { ((returned,b.1),match rc {
        Ok(n)=>if n<=returned.len() {Ok(n)} else {Err(2u8)},
        Err(e)=>Err(e),
    }) }
}

// The backend image is supplied by the caller. This covers only work
// with a terminal result, never withdrawal of a kernel-owned allocation.
fn request<T>(a:&PAtomicWeakU8,b:Buffer<T>,write:bool,returned:Vec<u8>,rc:Result<usize,u8>,
    early:bool,late:bool,Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(current):Ghost<u8>)->(out:ResultPath<T>)
    requires a.loc()==old(p).loc(),offered(*old(p),base,current),
    ensures match out {
        ResultPath::Retry(held)=>held==b && *final(p)==*old(p),
        ResultPath::Unpublished(pair)=>pair==checked(b,returned,rc,current)
            && frontier(*final(p),base,base+1,if current==0 {1u8}else{2u8}),
        ResultPath::Published(reply)=>frontier(*final(p),base,base+2,3u8)
            && reply==if early || late {Err(checked(b,returned,rc,current))} else {Ok(checked(b,returned,rc,current))},
    }
{
    let path=match admit(a,b,write,Tracked(&mut *p),Tracked(&mut *v),Ghost(base),Ghost(current)) {
        Err(held)=>return ResultPath::Retry(held),
        Ok(path)=>path,
    };
    let (buffer,result)=match path {
        Transfer::Cancelled(input)=>(input,Err(1u8)),
        Transfer::Empty(input)=>(input,Ok(0usize)),
        Transfer::Read(input,_) | Transfer::Write(input)=>((returned,input.1),rc),
    };
    let pair=files::checked_buffer(buffer,result,2u8);
    let ghost phase=if current==0 {1u8} else {2u8};
    match settle(a,pair,early,late,Tracked(p),Tracked(v),Ghost(base),Ghost(phase)) {
        Ok(reply)=>ResultPath::Published(reply),
        Err(held)=>ResultPath::Unpublished(held),
    }
}

// A strong CAS cannot miss under the actual observation relation:
// the driver has already observed the last change and no other
// actor can advance this phase before it publishes the reply.
proof fn no_terminal_miss(p:AtomicPointsTo<u8>,base:nat,phase:u8,actual:u8,
    start:ThreadView,end:ThreadView,acq:ThreadView,op:UpdateData)
    requires installed(p,start,base,phase),
        update_fail(p,p,start,end,acq,actual,lost_order(),op),
    ensures actual==phase,
{
    assert(p.hist().contains_timestamp(op.load_timestamp));
    assert(op.load_timestamp==base+1);
}

fn owner_round<T>(a:&PAtomicWeakU8,owner:T,bytes:Vec<u8>,write:bool,
    returned:Vec<u8>,rc:Result<usize,u8>,early:bool,late:bool,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(v):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(current):Ghost<u8>)->(out:T)
    requires a.loc()==old(p).loc(),offered(*old(p),base,current),
    ensures out==owner,
{
    let (ptr,Tracked(perm))=PPtr::new(owner);
    let path=request(a,(bytes,ptr),write,returned,rc,early,late,Tracked(p),Tracked(v),Ghost(base),Ghost(current));
    let back=match path {
        ResultPath::Retry(b)=>b.1,
        ResultPath::Unpublished(pair)=>pair.0.1,
        ResultPath::Published(Ok(pair)) | ResultPath::Published(Err(pair))=>pair.0.1,
    };
    back.into_inner(Tracked(perm))
}
}
