// Connect the local claimed-to-cleaning restriction to either form
// of supported cancellation. This does not require all requests to win.
include!("worker_turn.rs");
mod stop {
    use vstd::prelude::*;
    use super::phase::Abort;
    use super::cycle::{Cycle,valid_cycle,turn_step};
    include!("../../verus-async/proofs/shared/worker_stop.rs");
}
use stop::after_stop;
verus! {
spec fn claim_phase(epoch:nat,words:nat,phase:Turn)->Cycle {
    let tour=Tour{distance:0,words,search:Search{selected:true,depth:0,ahead:0}};
    cycle_at(Work{task:Task{phase,remaining:0},tour},epoch)
}

spec fn suppressed(epoch:nat,words:nat,runs:bool)->bool {
    let s=claim_phase(epoch,words,Turn::Claimed);
    let t=if runs {claim_phase(epoch+1,words,Turn::Captured)}
        else {claim_phase(epoch,words,Turn::Cleaning)};
    &&& after_stop(epoch)(s,t)
    &&& turn_service()(s,t)
    &&& t.epoch<=epoch
}

// The acquire is allowed to read a later cancellation store. The
// selected publication is recovered from the physical Pop, not supplied
// as an external source annotation. No future poll is needed for cleanup.
fn sticky_claim<T>(job:&mut Option<T>,head:u64,take:Result<u64,u64>,value:bool,
        Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,Ghost(j):Ghost<int>,Ghost(c):Ghost<Cancel>,
        Ghost(words):Ghost<nat>,Ghost(epoch):Ghost<nat>)->(out:(u8,bool,T))
    requires words>0,old(job).is_some(),physical(f,j),id<7,f.ops[j]==Change::Pop(id),
        head==f.q[j].previous,take==Ok(head),
        0<=c.index<c.stores.len(),c.stores[0].before.hist().is_singleton(c.init,(false,c.view)),
        forall|k:int|0<=k<c.stores.len() ==> posted(#[trigger] c.stores[k]) && c.init<c.stores[k].ts,
        forall|k:int|0<k<c.stores.len() ==> #[trigger] c.stores[k].before==c.stores[k-1].after,
        forall|k:int| #[trigger] source(f.q,carries_byte(id),k,j) ==> {
            let w=f.wakes[k];
            &&& w.claim<=c.wake<w.begin
            &&& w.gate[c.wake].start.contains(c.stores[c.index].end)
            &&& w.gate[w.begin].order==begin_order()
            &&& w.gate[w.begin].next==IDLE
            &&& w.gate[w.begin].start.contains(f.q[j].end)
            &&& c.before.contains(w.gate[w.begin].end)
        },
        load_acquire(c.stores.last().after,c.before,c.after,value,c.time,c.msg),
    ensures selected_byte(f,j,out.0),out.0==id,!out.1,out.2==old(job).unwrap(),final(job).is_none(),
        c.time>=c.stores[c.index].ts,c.after.contains(c.stores[c.index].start),
        suppressed(epoch,words,out.1),
{
    let selected=take_owner(head,take,Ghost(f),Ghost(j)).unwrap();
    assert(selected==id);
    proof {
        suppress(f,id,j,c.stores,c.index,c.init,c.view,c.wake,c.before,c.after,c.msg,c.time,value);
    }
    let run=observed_poll(value);
    assert(!run);
    let owned=take_job(job,false).unwrap();
    (selected,run,owned)
}

// Post-Pending remote cancellation disarms the worker instead of
// loading the local flag. It may rearm at the previous epoch only.
proof fn stopped_trace(r:Resume,words:nat,epoch:nat)
    requires resuming(r),words>0,
    ensures turn_at(r,r.take,words,epoch)==claim_phase(epoch+1,words,Turn::Claimed),
        turn_at(r,r.take+1,words,epoch)==claim_phase(epoch+1,words,Turn::Cleaning),
        suppressed(epoch+1,words,false),
        forall|k:int|r.put-3<k<=r.take+3 ==>
            #[trigger] after_stop(epoch+1)(turn_at(r,k-1,words,epoch),turn_at(r,k,words,epoch)),
{
    turn_trace(r,words,epoch);
    assert forall|k:int|r.put-3<k<=r.take+3 implies
            #[trigger] after_stop(epoch+1)(turn_at(r,k-1,words,epoch),turn_at(r,k,words,epoch)) by {
        let s=turn_at(r,k-1,words,epoch);
        let t=turn_at(r,k,words,epoch);
        assert(turn_step()(s,t));
        if s.epoch==epoch+1 && s.work.task.phase==Turn::Claimed {assert(k==r.take+1);}
    }
}
}
