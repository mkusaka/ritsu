// The caller supplies a physical receive and the adjacent gate reset.
// Neither the poll boundary nor the parking cut presupposes a later wake.
include!("worker_suspension.rs");
mod demand {
    use vstd::prelude::*;
    use super::phase::Abort;
    use super::cycle::{Cycle,valid_cycle,turn_service,rearmed};
    include!("../../verus-async/proofs/shared/worker_idle.rs");
}
use demand::{Demand,demand_step,suspend};

verus! {
spec fn request(epoch:nat,words:nat,phase:Turn,idle:bool)->Demand {
    Demand{cycle:claim_phase(epoch,words,phase),parked:idle}
}
spec fn dormant(epoch:nat,words:nat)->Demand {
    request(epoch,words,Turn::Claimed,true)
}
fn park_claim<F>(job:Payload<F>,credit:&mut Option<usize>,worker:&mut Option<Option<u8>>,
        parent:Option<usize>,head:u64,take:Result<u64,u64>,
        Ghost(f):Ghost<Flow>,Ghost(j):Ghost<int>,Ghost(reset):Ghost<Rmw<u8>>,
        Ghost(id):Ghost<u8>,Ghost(s):Ghost<Seat>,Ghost(epoch):Ghost<nat>,Ghost(words):Ghost<nat>)
        ->(out:Payload<F>)
    requires job.live(),old(credit).is_some(),old(worker).is_some(),words>0,
        physical(f,j),id<7,f.ops[j]==Change::Pop(id),head==f.q[j].previous,take==Ok(head),
        between(f.frames[j].post[id as int],s,Event::Begin(reset)),
        reset.start.contains(f.q[j].end),
    ensures out==job,out.live(),*final(credit)==*old(credit),*final(worker)==Some(Some(id)),
        safe(s,false),s==initial(f.frames[j].pre[id as int].generation),
        !rows(f.q[j].next).contains(id),reset.end.contains(f.q[j].end),
        suspend(request(epoch,words,Turn::Claimed,false),dormant(epoch,words)),
        demand_step()(request(epoch,words,Turn::Claimed,false),dormant(epoch,words)),
{
    let byte=take_owner(head,take,Ghost(f),Ghost(j)).unwrap();
    assert(byte==id);
    proof {
        pop_state(f,j,id);
        derive(f,j);
        interleaved(f.frames[j].post[id as int],s,Event::Begin(reset),false);
        retained(reset);
        ThreadView::contains_trans(reset.end,reset.start,f.q[j].end);
    }
    let Payload{body,perm}=job;
    let right=reply::pending_registered(body,perm,credit,worker,byte,parent);
    Payload{body,perm:right}
}

fn wake_dormant(prior:u8,Ghost(s):Ghost<Seat>,Ghost(t):Ghost<Seat>,Ghost(notify):Ghost<Rmw<u8>>,
        Ghost(epoch):Ghost<nat>,Ghost(words):Ghost<nat>)->(out:bool)
    requires words>0,s==initial(s.generation),between(s,t,Event::Notify(notify)),
        prior==notify.previous,
    ensures out,safe(t,false),t.generation==s.generation,t.owed,t.publisher==Some(notify),
        demand_step()(dormant(epoch,words),request(epoch+1,words,Turn::Owed,false)),
{
    proof {interleaved(s,t,Event::Notify(notify),false);}
    post_worker(prior)
}

proof fn cancel_dormant(r:Resume,words:nat,epoch:nat)
    requires resuming(r),words>0,
    ensures r.waiting==initial(r.waiting.generation),
        demand_step()(dormant(epoch,words),Demand{cycle:turn_at(r,r.put-2,words,epoch),parked:false}),
        forall|k:int|r.put-2<k<=r.take+3 ==> #[trigger] demand_step()(
            Demand{cycle:turn_at(r,k-1,words,epoch),parked:false},
            Demand{cycle:turn_at(r,k,words,epoch),parked:false}),
{
    let f=r.f;
    let j=r.old;
    let b=r.id;
    let i=selection(f,b,j);
    pop_state(f,j,b);
    derive(f,j);
    interleaved(f.frames[j].post[b as int],r.waiting,Event::Begin(r.enter),false);
    turn_trace(r,words,epoch);
    assert forall|k:int|r.put-2<k<=r.take+3 implies #[trigger] demand_step()(
            Demand{cycle:turn_at(r,k-1,words,epoch),parked:false},
            Demand{cycle:turn_at(r,k,words,epoch),parked:false}) by {
        assert(turn_step()(turn_at(r,k-1,words,epoch),turn_at(r,k,words,epoch)));
        assert(refined_step(r,k,words)) by {work_trace(r,words);}
    }
}
}
