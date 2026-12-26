// A finite number of Pending results under fair wake completion,
// worker attempts (including misses), cleanup and join observation.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
mod packet {
    use vstd::prelude::*;
    include!("../proofs/shared/packet_progress.rs");
    include!("../proofs/shared/task_progress.rs");
}
mod scan {
    use vstd::prelude::*;
    include!("../proofs/shared/probe_progress.rs");
    include!("../proofs/shared/probe_tour.rs");
}
use packet::{Task,Abort,legal,task_rank,step_task};
use scan::{Tour,Search,visit,routed,turns,route_bound,advance_tour};
include!("../proofs/shared/worker_service.rs");

verus! {
spec fn work(n:nat)->StatePred<Work> {
    |s:Work|aligned(s) && work_rank(s)<=n
}

proof fn enabled_work(s:Work)
    requires aligned(s),
    ensures enabled(serves())(s),
{
    let phase=match s.task.phase {
        Abort::Captured=>Abort::Owed,
        Abort::Owed=>Abort::Published(0),
        Abort::Published(n)=>if n==0 {Abort::Claimed} else {Abort::Published((n-1) as nat)},
        Abort::Claimed=>Abort::Cleaning,
        Abort::Cleaning=>Abort::Resolved,
        Abort::Resolved=>Abort::Taken,
        Abort::Taken=>{assert(serves()(s,s));return;},
    };
    let search=match phase {
        Abort::Published(n)=>{
            let depth=if s.task.phase==Abort::Owed {1nat} else {(s.tour.search.depth-1) as nat};
            Search{ahead:n,depth,selected:false}
        },
        _=>Search{ahead:0,depth:0,selected:true},
    };
    let t=Work{task:Task{phase,..s.task},tour:Tour{search,..s.tour}};
    assert(serves()(s,t));
}

proof fn through_join(model:TempPred<Work>,bound:nat)
    requires model.entails(always(lift_action(execute()))),model.entails(weak_fairness(serves())),
    ensures model.entails(lift_state(work(bound)).leads_to(lift_state(work(0)))),
        forall|s:Work| #[trigger] work(0)(s)==(aligned(s) && s.task.phase==Abort::Taken),
{
    let p=|n:nat|lift_state(work(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=work(n);
        let b=work((n-1) as nat);
        assert forall|s:Work| #[trigger] a(s) implies enabled(serves())(s) by {enabled_work(s);}
        assert forall|s:Work,t:Work|a(s) && #[trigger] execute()(s,t)
            implies a(t) && (serves()(s,t) ==> b(t)) by {
            if serves()(s,t) {
                if s.task.phase==Abort::Taken {observed(t);}
                else {work_descent(s,t);}
            }
        }
        wf1(model,execute(),serves(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(bound).leads_to(p(0))));
    assert forall|s:Work|#[trigger] work(0)(s)==(aligned(s) && s.task.phase==Abort::Taken) by {
        if aligned(s) {observed(s);}
    }
}
}
fn main() {}
