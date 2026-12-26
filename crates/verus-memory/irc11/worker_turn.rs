// Project the same physical receipt into an unbounded stream of
// requested polls. The finite budget is useful for termination, but
// the recurrent theorem does not depend on knowing it at runtime.
include!("worker_service.rs");
mod cycle {
    use vstd::prelude::*;
    use super::phase::Abort;
    use super::combined::{Work,aligned,serves,observed,work_rank,work_descent};
    include!("../../verus-async/proofs/shared/worker_turn.rs");
}
use cycle::{Cycle,turn_service,turn_step,valid_cycle};
verus! {
spec fn cycle_at(w:Work,epoch:nat)->Cycle {
    Cycle{epoch,work:Work{task:Task{remaining:0,..w.task},..w}}
}

proof fn erase_budget(a:Work,b:Work,epoch:nat)
    requires aligned(a),aligned(b),execute()(a,b),
    ensures ({
        let s=cycle_at(a,epoch);
        let t=cycle_at(b,if service::repoll(a.task,b.task) {epoch+1} else {epoch});
        &&& valid_cycle(s) && valid_cycle(t)
        &&& turn_step()(s,t)
        &&& a!=b ==> turn_service()(s,t)
    }),
{
    let s=cycle_at(a,epoch);
    if service::repoll(a.task,b.task) {
        assert(cycle::rearmed(s,cycle_at(b,epoch+1)));
    } else if a!=b {
        let t=cycle_at(b,epoch);
        assert(a.task.remaining==b.task.remaining);
        assert(step_task()(s.work.task,t.work.task));
        assert(serves_job()(s.work,t.work));
    }
}

spec fn turn_at(r:Resume,k:int,words:nat,epoch:nat)->Cycle {
    cycle_at(trace_work(r,k,words),if k==r.put-3 {epoch} else {epoch+1})
}

proof fn turn_trace(r:Resume,words:nat,epoch:nat)
    requires resuming(r),words>0,
    ensures turn_at(r,r.put-3,words,epoch).epoch==epoch,
        turn_at(r,r.put-3,words,epoch).work.task.phase==Turn::Claimed,
        turn_at(r,r.put-2,words,epoch).epoch==epoch+1,
        turn_at(r,r.put-2,words,epoch).work.task.phase==Turn::Captured,
        turn_at(r,r.take+3,words,epoch).epoch==epoch+1,
        turn_at(r,r.take+3,words,epoch).work.task.phase==Turn::Taken,
        forall|k:int|r.put-3<k<=r.take+3 ==>
            #[trigger] turn_step()(turn_at(r,k-1,words,epoch),turn_at(r,k,words,epoch)),
{
    work_trace(r,words);
    assert forall|k:int|r.put-3<k<=r.take+3 implies
            #[trigger] turn_step()(turn_at(r,k-1,words,epoch),turn_at(r,k,words,epoch)) by {
        let a=trace_work(r,k-1,words);
        let b=trace_work(r,k,words);
        assert(refined_step(r,k,words));
        assert(service::repoll(a.task,b.task)==(k==r.put-2));
        erase_budget(a,b,turn_at(r,k-1,words,epoch).epoch);
    }
}

proof fn visit_epoch(s:Tour,t:Tour,epoch:nat)
    requires tour::visit()(s,t),
    ensures turn_service()(cycle_at(scheduled(s,0),epoch),cycle_at(scheduled(t,0),epoch)),
        cycle::turn_rank(cycle_at(scheduled(t,0),epoch),epoch)
            <cycle::turn_rank(cycle_at(scheduled(s,0),epoch),epoch),
{
    lift_visit(s,t,0);
    erase_budget(scheduled(s,0),scheduled(t,0),epoch);
}
}
