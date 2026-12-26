// A condition variable can return spuriously. A sender may still owe
// its notify_one even after a competing caller consumed that payload.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/src/sleeper_steps.rs");
macro_rules! checked_sleep {
    (fn enroll($n:ident:&mut usize,$u:ident:usize,$c:ident:bool)->bool $join:block
     fn resume($m:ident:&mut usize) $leave:block
     fn signal($k:ident:usize)->bool $signal:block) => {
        verus! {
            fn enroll($n:&mut usize,$u:usize,$c:bool)->(out:bool)
                requires !$c && $u==0 ==> *old($n)<usize::MAX,
                ensures out==(!$c && $u==0),*final($n)==*old($n)+if out {1int}else{0int},
            $join
            fn resume($m:&mut usize)
                requires *old($m)>0,
                ensures *final($m)+1==*old($m),
            $leave
            fn signal($k:usize)->(out:bool)
                ensures out==($k>0),
            $signal
        }
    }
}
sleeper_steps!(checked_sleep);

verus! {
// Count includes both blocked and notified threads until reacquisition.
// Open channels need enough pending notifications and resumptions for
// buffered items whenever another thread remains genuinely blocked.
spec fn accounted(n:int,ready:nat,pending:nat,broadcast:bool,used:nat,closed:bool)->bool {
    &&& ready<=n
    &&& broadcast ==> closed
    &&& ready<n ==> if closed {broadcast} else {used<=ready+pending}
}
proof fn no_stranded(n:usize,used:nat,closed:bool)
    requires accounted(n as int,0,0,false,used,closed),n>0,
    ensures !closed,used==0,
{}

fn begin_wait(n:&mut usize,used:usize,closed:bool,Ghost(ready):Ghost<nat>,
    Ghost(pending):Ghost<nat>,Ghost(broadcast):Ghost<bool>)->(out:bool)
    requires accounted(*old(n) as int,ready,pending,broadcast,used as nat,closed),
        !closed && used==0 ==> *old(n)<usize::MAX,
    ensures accounted(*final(n) as int,ready,pending,broadcast,used as nat,closed),
        out==(!closed && used==0),*final(n)==*old(n)+if out {1int}else{0int},
{
    enroll(n,used,closed)
}

fn push_signal<T>(fifo:&mut VecDeque<T>,n:usize,limit:usize,value:T,
    Ghost(ready):Ghost<nat>,Ghost(pending):Ghost<nat>)->(out:bool)
    requires accounted(n as int,ready,pending,false,old(fifo)@.len(),false),
        old(fifo)@.len()<limit,
    ensures final(fifo)@==old(fifo)@.push(value),
        accounted(n as int,ready,pending+if out {1nat}else{0nat},false,final(fifo)@.len(),false),
{
    let _=payload_transfer::send(fifo,false,limit,value);
    signal(n)
}

proof fn competitor(n:usize,used:nat,after:nat,closed:bool,ready:nat,pending:nat,broadcast:bool)
    requires accounted(n as int,ready,pending,broadcast,used,closed),after<=used,
    ensures accounted(n as int,ready,pending,broadcast,after,closed),
{}

struct Shutdown {
    blocked:nat,
    ready:nat,
    broadcast:bool,
}
spec fn view(n:int,ready:nat,broadcast:bool)->Shutdown {
    Shutdown{blocked:(n-ready) as nat,ready,broadcast}
}
spec fn notify_all()->ActionPred<Shutdown>{
    |s:Shutdown,t:Shutdown|s.broadcast && t==Shutdown{
        blocked:0,ready:s.ready+s.blocked,broadcast:false}
}
spec fn notify_one()->ActionPred<Shutdown>{
    |s:Shutdown,t:Shutdown|s.blocked>0 && t==Shutdown{
        blocked:(s.blocked-1) as nat,ready:s.ready+1,..s}
}
spec fn returned()->ActionPred<Shutdown>{
    |s:Shutdown,t:Shutdown|s.ready>0 && t==Shutdown{ready:(s.ready-1) as nat,..s}
}
spec fn shutdown_step()->ActionPred<Shutdown>{
    |s:Shutdown,t:Shutdown| s==t || notify_all()(s,t) || notify_one()(s,t) || returned()(s,t)
}

proof fn sent_or_spurious(n:usize,used:nat,closed:bool,ready:nat,pending:nat,broadcast:bool,spurious:bool)
    requires accounted(n as int,ready,pending,broadcast,used,closed),
        !spurious ==> pending>0,
    ensures ({
        let after=if ready<n {ready+1} else {ready};
        let left=if spurious {pending} else {(pending-1) as nat};
        accounted(n as int,after,left,broadcast,used,closed)
            && shutdown_step()(view(n as int,ready,broadcast),view(n as int,after,broadcast))
    }),
{}
proof fn broadcast_delivery(n:usize,used:nat,ready:nat,pending:nat)
    requires accounted(n as int,ready,pending,true,used,true),
    ensures accounted(n as int,n as nat,pending,false,used,true),
        notify_all()(view(n as int,ready,true),view(n as int,n as nat,false)),
{}

fn wake_read<T>(fifo:&mut VecDeque<T>,n:&mut usize,closed:bool,
    Ghost(ready):Ghost<nat>,Ghost(pending):Ghost<nat>,Ghost(broadcast):Ghost<bool>)
    ->(out:Option<Option<T>>)
    requires accounted(*old(n) as int,ready,pending,broadcast,old(fifo)@.len(),closed),ready>0,
    ensures accounted(*final(n) as int,(ready-1) as nat,pending,broadcast,final(fifo)@.len(),closed),
        out.is_some()==(closed || old(fifo)@.len()>0),
        if old(fifo)@.len()>0 {
            out==Some(Some(old(fifo)@[0])) && final(fifo)@.len()+1==old(fifo)@.len()
        } else {final(fifo)@.len()==0 && (closed ==> out==Some(None::<T>))},
        closed ==> returned()(view(*old(n) as int,ready,broadcast),view(*final(n) as int,(ready-1) as nat,broadcast)),
{
    resume(n);
    if enroll(n,fifo.len(),closed) {None}
    else {Some(payload_transfer::receive(fifo,closed))}
}
}

verus! {
fn wake_read_batch<T>(fifo:&mut VecDeque<T>,batch:&mut VecDeque<T>,n:&mut usize,closed:bool,
    Ghost(ready):Ghost<nat>,Ghost(pending):Ghost<nat>,Ghost(broadcast):Ghost<bool>)
    ->(out:Option<bool>)
    requires accounted(*old(n) as int,ready,pending,broadcast,old(fifo)@.len(),closed),
        ready>0,old(batch)@.len()==0,
    ensures accounted(*final(n) as int,(ready-1) as nat,pending,broadcast,final(fifo)@.len(),closed),
        out.is_some()==(closed || old(fifo)@.len()>0),
        out==Some(true) <==> old(fifo)@.len()>0,
        final(fifo)@.len()==0,final(batch)@==old(fifo)@,
        closed ==> returned()(view(*old(n) as int,ready,broadcast),view(*final(n) as int,(ready-1) as nat,broadcast)),
{
    resume(n);
    if enroll(n,fifo.len(),closed) {
        assert(batch@ =~= old(fifo)@);
        None
    } else {Some(payload_transfer::batch(fifo,batch))}
}

fn schedule_broadcast<T>(fifo:&mut VecDeque<T>,closed:&mut bool,discard:bool,n:usize,
    Ghost(ready):Ghost<nat>,Ghost(pending):Ghost<nat>,Ghost(broadcast):Ghost<bool>)
    ->(out:bool)
    requires accounted(n as int,ready,pending,broadcast,old(fifo)@.len(),*old(closed)),
    ensures *final(closed),out==!*old(closed),
        accounted(n as int,ready,pending,broadcast || out,final(fifo)@.len(),true),
{
    let (batch,_)=close_channel!(payload_transfer::close_fifo(fifo,closed,discard),(),());
    batch.is_some()
}

spec fn posted(bound:nat)->StatePred<Shutdown>{
    |s:Shutdown|s.broadcast && s.blocked+s.ready<=bound
}
spec fn draining(bound:nat)->StatePred<Shutdown>{
    |s:Shutdown|!s.broadcast && s.blocked==0 && s.ready<=bound
}
spec fn return_service()->ActionPred<Shutdown>{
    |s:Shutdown,t:Shutdown| if s.ready==0 {s==t} else {returned()(s,t)}
}

// No finite-interference assumption is needed after closure. Even if
// unread payloads are stolen, each resumption finishes without rejoining.
proof fn shutdown_drains(model:TempPred<Shutdown>,bound:nat)
    requires model.entails(always(lift_action(shutdown_step()))),
        model.entails(weak_fairness(notify_all())),
        model.entails(weak_fairness(return_service())),
    ensures model.entails(lift_state(posted(bound)).leads_to(lift_state(draining(0)))),
        model.entails(lift_state(draining(bound)).leads_to(lift_state(draining(0)))),
{
    assert forall|s:Shutdown| #[trigger] posted(bound)(s) implies enabled(notify_all())(s) by {
        assert(notify_all()(s,Shutdown{blocked:0,ready:s.ready+s.blocked,broadcast:false}));
    }
    wf1(model,shutdown_step(),notify_all(),posted(bound),draining(bound));
    let p=|n:nat|lift_state(draining(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        assert forall|s:Shutdown| #[trigger] draining(n)(s) implies enabled(return_service())(s) by {
            if s.ready==0 {assert(return_service()(s,s));}
            else {assert(return_service()(s,Shutdown{ready:(s.ready-1) as nat,..s}));}
        }
        wf1(model,shutdown_step(),return_service(),draining(n),draining((n-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(bound).leads_to(p(0))));
    leads_to_trans(model,lift_state(posted(bound)),p(bound),p(0));
}
}
