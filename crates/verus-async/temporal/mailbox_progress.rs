// A single live mailbox operation. When another sender takes capacity
// first, one unit of the finite overtaking allowance is consumed. Closure
// cannot be overtaken. An exclusive receiver cannot lose a published item.
mod mailbox {
mod quota { include!("../proofs/budget.rs"); }
use super::{Phase as WaitPhase,Cursor,distance,turn,detach,service,next,Head,Tail,fifo,members,cancel_event};
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::std_specs::btree::btree_map_wf;
include!("../../ritsu/proofs/mailbox.rs");
include!("../../ritsu/src/mailbox_retry.rs");

verus! {
struct Retry { wait:Cursor, overtakes:nat, sealed:bool }
spec fn possible(s:Retry)->bool {
    (s.sealed || s.wait.phase==WaitPhase::Done) ==> s.wait.dirty
}
spec fn step()->ActionPred<Retry> {
    |s:Retry,t:Retry| possible(s) && possible(t) && (s.sealed ==> t.sealed) && (
        (s.overtakes==t.overtakes && next()(s.wait,t.wait)) ||
        (s.wait.phase!=WaitPhase::Done && s.wait.phase==t.wait.phase &&
            s.wait.dirty && !t.wait.dirty && s.overtakes==t.overtakes+1)
    )
}
spec fn advance()->ActionPred<Retry> {
    |s:Retry,t:Retry|step()(s,t) && if s.wait.dirty {
        service()(s.wait,t.wait)
    } else { t.wait.dirty }
}
spec fn pending(s:Retry)->nat {
    if s.wait.phase==WaitPhase::Done {0} else {
        s.overtakes*5+(if s.wait.dirty {distance(s.wait)} else {5nat})
    }
}
spec fn within(n:nat)->StatePred<Retry> {
    |s:Retry|possible(s) && pending(s)<=n
}
proof fn decreases_on_service(s:Retry,t:Retry)
    requires step()(s,t),
    ensures pending(t)<=pending(s),
        advance()(s,t) && s.wait.phase!=WaitPhase::Done ==> pending(t)<pending(s),
        s.sealed ==> t.sealed && t.wait.dirty,
{
}
proof fn finish(model:TempPred<Retry>,n:nat)
    requires model.entails(always(lift_action(step()))),
        model.entails(weak_fairness(advance())),
    ensures model.entails(lift_state(within(n)).leads_to(lift_state(within(0)))),
        forall|s:Retry| #[trigger] within(0)(s)==(possible(s) && s.wait.phase==WaitPhase::Done),
{
    let p=|k:nat|lift_state(within(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        let m=(k-1) as nat;
        assert forall|s:Retry| #[trigger] within(k)(s) implies enabled(advance())(s) by {
            let wait=if !s.wait.dirty { Cursor{dirty:true,..s.wait} }
                else if s.wait.phase==WaitPhase::Waiting {detach(s.wait)} else {turn(s.wait)};
            assert(advance()(s,Retry{wait,..s}));
        }
        assert forall|s:Retry,t:Retry| within(k)(s) && #[trigger] step()(s,t)
            implies (within(k)(t) || within(m)(t)) && (advance()(s,t) ==> within(m)(t)) by {
            decreases_on_service(s,t);
        }
        wf1(model,step(),advance(),within(k),within(m));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(n).leads_to(p(0))));
}

spec fn ready(b:[u8;8],writer:bool)->bool {
    closed(b) || if writer {len(b)<7} else {len(b)>0}
}
spec fn view(b:[u8;8],writer:bool,phase:WaitPhase,n:nat)->Retry {
    Retry{wait:Cursor{phase,dirty:ready(b,writer)},overtakes:n,sealed:closed(b)}
}
proof fn close_step(b:[u8;8],c:[u8;8],writer:bool,phase:WaitPhase,n:nat)
    requires valid(b),valid(c),closed(c),contents(b)==contents(c),phase!=WaitPhase::Done,
    ensures step()(view(b,writer,phase,n),view(c,writer,phase,n)),
        !ready(b,writer) ==> advance()(view(b,writer,phase,n),view(c,writer,phase,n)),
        view(c,writer,phase,n).wait.dirty,
{}
proof fn competing_sender(b:[u8;8],c:[u8;8],writer:bool,phase:WaitPhase,n:nat,id:u8)
    requires valid(b),valid(c),!closed(b),!closed(c),phase!=WaitPhase::Done,
        contents(c)==contents(b).push(id),writer && len(c)==7 ==> n>0,
    ensures step()(view(b,writer,phase,n),
        view(c,writer,phase,if writer && len(c)==7 {(n-1) as nat}else{n})),
        !writer ==> ready(c,false),
{ assert(contents(c).len()==contents(b).len()+1); assert(len(c)==len(b)+1); }
proof fn consumer_releases_capacity(b:[u8;8],c:[u8;8],phase:WaitPhase,n:nat)
    requires valid(b),valid(c),closed(c)==closed(b),phase!=WaitPhase::Done,
        contents(b)==seq![b[0]]+contents(c),
    ensures step()(view(b,true,phase,n),view(c,true,phase,n)),
        !ready(b,true) ==> advance()(view(b,true,phase,n),view(c,true,phase,n)),
{ assert(contents(b).len()==contents(c).len()+1); assert(len(b)==len(c)+1); }

enum TrySendError<T>{Full(T),Closed(T)}
}

macro_rules! check_retry {
    (fn resolve_send<T>($s:ident:Result<(),TrySendError<T>>)->Result<Result<(),T>,T> $send:block
     fn resolve_receive<T>($r:ident:Result<T,RecvError>)->Option<Option<T>> $receive:block) => {
        verus! {
            fn resolve_send<T>($s:Result<(),TrySendError<T>>)->(out:Result<Result<(),T>,T>)
                ensures out==match $s {
                    Ok(())=>Ok(Ok(())),
                    Err(TrySendError::Full(v))=>Err(v),
                    Err(TrySendError::Closed(v))=>Ok(Err(v)),
                },
            $send
            fn resolve_receive<T>($r:Result<T,RecvError>)->(out:Option<Option<T>>)
                ensures out==match $r {
                    Ok(v)=>Some(Some(v)),
                    Err(RecvError::Empty)=>None,
                    Err(RecvError::Closed)=>Some(None),
                },
            $receive
        }
    }
}
mailbox_retry!(check_retry);

verus! {
spec fn rechecked(phase:WaitPhase,done:bool)->WaitPhase {
    if done {WaitPhase::Done}
    else if phase==WaitPhase::Check {WaitPhase::Initialize}
    else {WaitPhase::Poll(phase->Recheck_0)}
}

fn attempt_send<T>(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    slots:&mut [Option<T>;7],sealed:bool,value:T,Ghost(b):Ghost<[u8;8]>,Ghost(phase):Ghost<WaitPhase>)
    ->(out:Result<Result<(),T>,T>)
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),sealed==closed(b),
        !sealed ==> aligned(contents(b),old(slots)@),phase==WaitPhase::Check || phase is Recheck,
    ensures final(p).id()==cell.id(),out.is_ok()==ready(b,true),
        turn(view(b,true,phase,0).wait).phase==rechecked(phase,out.is_ok()),
        (out==Ok(Ok(())))==(!sealed && len(b)<7),
        sealed ==> out==Ok(Err(value)),
        !ready(b,true) ==> out==Err(value),
        out!=Ok(Ok(())) ==> final(slots)@==old(slots)@ && final(p).value()==enc(b),
        out==Ok(Ok(())) ==> mailbox(final(p).value(),final(slots)@,
            payloads(contents(b),old(slots)@).push(value),false),
{
    let result=send(cell,Tracked(&mut *p),slots,sealed,value,Ghost(b));
    resolve_send(match result {
        Ok(())=>Ok(()),
        Err(v)=>if sealed {Err(TrySendError::Closed(v))} else {Err(TrySendError::Full(v))},
    })
}

fn attempt_receive<T>(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    slots:&mut [Option<T>;7],Ghost(b):Ghost<[u8;8]>,Ghost(phase):Ghost<WaitPhase>)
    ->(out:Option<Option<T>>)
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),
        aligned(contents(b),old(slots)@),phase==WaitPhase::Check || phase is Recheck,
    ensures final(p).id()==cell.id(),out.is_some()==ready(b,false),
        turn(view(b,false,phase,0).wait).phase==rechecked(phase,out.is_some()),
        len(b)==0 ==> final(slots)@==old(slots)@ && final(p).value()==enc(b),
        len(b)==0 && closed(b) ==> out==Some(None),
        len(b)>0 ==> out==Some(Some(payloads(contents(b),old(slots)@)[0])) &&
            mailbox(final(p).value(),final(slots)@,payloads(contents(b),old(slots)@).drop_first(),closed(b)),
{
    resolve_receive(receive(cell,Tracked(p),slots,Ghost(b)))
}

// One metered attempt. The first result component is notification debt.
// A successful commit spends before transferring that debt. A closed
// rejection spends in the outer loop and owes no callback. Zero quota
// never enters the slot critical section or changes the private offer.
fn metered_send<T>(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    slots:&mut [Option<T>;7],sealed:bool,value:T,left:u32,
    Ghost(b):Ghost<[u8;8]>,Ghost(phase):Ghost<WaitPhase>)
    ->(out:(bool,Result<Result<(),T>,T>,u32))
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),sealed==closed(b),
        !sealed ==> aligned(contents(b),old(slots)@),phase==WaitPhase::Check || phase is Recheck,
    ensures final(p).id()==cell.id(),out.1.is_ok()==(left>0 && ready(b,true)),
        out.2+(if out.1.is_ok() {1int} else {0int})==left,
        out.0==(out.1==Ok(Ok(()))),out.0==(left>0 && !sealed && len(b)<7),
        left>0 && sealed ==> out.1==Ok(Err(value)),
        !out.1.is_ok() ==> out.1==Err(value),
        !out.0 ==> final(slots)@==old(slots)@ && final(p).value()==enc(b),
        out.0 ==> mailbox(final(p).value(),final(slots)@,
            payloads(contents(b),old(slots)@).push(value),false),
{
    if left==0 {return (false,Err(value),left);}
    let answer=attempt_send(cell,Tracked(&mut *p),slots,sealed,value,Ghost(b),Ghost(phase));
    assert((answer==Ok(Ok(())))==(!sealed && len(b)<7));
    if let Ok(Ok(()))=answer {
        assert(mailbox(p.value(),slots@,payloads(contents(b),old(slots)@).push(value),false));
    }
    match answer {
        Ok(Ok(()))=>(true,Ok(Ok(())),quota::charge(left).0),
        Ok(Err(v))=>(false,Ok(Err(v)),quota::charge(left).0),
        Err(v)=>(false,Err(v),left),
    }
}

fn metered_receive<T>(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    slots:&mut [Option<T>;7],left:u32,Ghost(b):Ghost<[u8;8]>,Ghost(phase):Ghost<WaitPhase>)
    ->(out:(bool,Option<Option<T>>,u32))
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),
        aligned(contents(b),old(slots)@),phase==WaitPhase::Check || phase is Recheck,
    ensures final(p).id()==cell.id(),out.1.is_some()==(left>0 && ready(b,false)),
        out.2+(if out.1.is_some() {1int} else {0int})==left,
        out.0==(left>0 && len(b)>0),
        left>0 && len(b)==0 && closed(b) ==> out.1==Some(None),
        !out.0 ==> final(slots)@==old(slots)@ && final(p).value()==enc(b),
        out.0 ==> out.1==Some(Some(payloads(contents(b),old(slots)@)[0])) &&
            mailbox(final(p).value(),final(slots)@,payloads(contents(b),old(slots)@).drop_first(),closed(b)),
{
    if left==0 {return (false,None,left);}
    let answer=attempt_receive(cell,Tracked(&mut *p),slots,Ghost(b),Ghost(phase));
    match answer {
        Some(Some(v))=>(true,Some(Some(v)),quota::charge(left).0),
        Some(None)=>(false,Some(None),quota::charge(left).0),
        None=>(false,None,left),
    }
}

// Dropping a parked future releases its observer and the private offer
// independently of a concurrent detach. It never touches a queued value.
fn withdraw<T,W>(head:&mut Head<W>,tail:&mut Tail<W>,ticket:u128,
    offer:Option<T>,slots:&[Option<T>;7],cell:&PAtomicU64,Tracked(p):Tracked<&PermissionU64>)
    ->(out:(Option<W>,Option<T>))
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),p.id()==cell.id(),
    ensures out.1==offer,
        out.0.is_some()==members(*old(head),old(tail)@).contains_key(ticket),
        members(*final(head),final(tail)@)==members(*old(head),old(tail)@).remove(ticket),
        fifo(*final(head),final(tail)@),btree_map_wf(final(tail)),
{
    (cancel_event(head,tail,ticket),offer)
}
}

verus! {
// The detached map retains exactly the registered observer. Dispatch
// remains outside the lock and is assumed eventually serviced.
fn notify_blocked<W>(head:&mut Head<Option<W>>,tail:&mut Tail<Option<W>>,
    ticket:u128,Ghost(s):Ghost<Retry>)->(batch:(Head<Option<W>>,Tail<Option<W>>))
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
        members(*old(head),old(tail)@).contains_key(ticket),
        members(*old(head),old(tail)@)[ticket].is_some(),
        s.wait.phase==WaitPhase::Waiting,s.wait.dirty,
    ensures members(batch.0,batch.1@)[ticket]==members(*old(head),old(tail)@)[ticket],
        !members(*final(head),final(tail)@).contains_key(ticket),
        advance()(s,Retry{wait:detach(s.wait),..s}),
        pending(Retry{wait:detach(s.wait),..s})<pending(s),
{
    super::broadcast(head,tail,ticket,Ghost(s.wait))
}

spec fn sealed_bound(n:nat)->StatePred<Retry> {
    |s:Retry|s.sealed && possible(s) && distance(s.wait)<=n
}
spec fn after_close()->ActionPred<Retry>{
    |s:Retry,t:Retry|s.sealed && advance()(s,t)
}
// No space, publication or finite barging premise is needed after closure.
proof fn complete_after_close(model:TempPred<Retry>)
    requires model.entails(always(lift_action(step()))),
        model.entails(weak_fairness(after_close())),
    ensures model.entails(lift_state(sealed_bound(4)).leads_to(lift_state(sealed_bound(0)))),
        forall|s:Retry| #[trigger] sealed_bound(4)(s)==(s.sealed && possible(s)),
        forall|s:Retry| #[trigger] sealed_bound(0)(s)==(s.sealed && possible(s) && s.wait.phase==WaitPhase::Done),
{
    let p=|k:nat|lift_state(sealed_bound(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        assert forall|s:Retry| #[trigger] sealed_bound(k)(s) implies enabled(after_close())(s) by {
            let wait=if s.wait.phase==WaitPhase::Waiting {detach(s.wait)} else {turn(s.wait)};
            assert(after_close()(s,Retry{wait,..s}));
        }
        wf1(model,step(),after_close(),sealed_bound(k),sealed_bound((k-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(4).leads_to(p(0))));
}
}
}
