// Unlike recurrent service, a continuously parked job has no fairness
// obligation. A real wake creates a new request. Only a request that is
// still active needs publisher or worker service.
include!("worker_resolution.rs");
include!("../proofs/shared/worker_idle.rs");

verus! {
spec fn active_role(post:bool)->ActionPred<Demand> {
    |s:Demand,t:Demand|(!s.parked || cfg!(drive_parked_control)) && demand_step()(s,t)
        && (suspend(s,t) || drive(post)(s.cycle,t.cycle))
}
spec fn discharged(goal:nat)->StatePred<Demand> {
    |s:Demand|admissible(s) && s.cycle.epoch>=goal
        && (s.parked || resolved(s.cycle) || s.cycle.epoch>goal)
}
spec fn outstanding(goal:nat,w:nat,n:nat)->StatePred<Demand> {
    |s:Demand|!s.parked && !resolved(s.cycle) && s.cycle.epoch==goal
        && before_resolution(goal,w,n)(s.cycle)
}
spec fn within(goal:nat,w:nat,n:nat)->StatePred<Demand> {
    |s:Demand|discharged(goal)(s) || outstanding(goal,w,n)(s)
}

proof fn active_enabled(s:Demand,post:bool)
    requires admissible(s),!s.parked,
    ensures enabled(active_role(post))(s),
{
    if resolved(s.cycle) || publisher(s.cycle)!=post {
        assert(active_role(post)(s,s));
    } else {
        enabled_cycle(s.cycle);
        let u=choose|u:Cycle| #[trigger] turn_service()(s.cycle,u);
        let t=Demand{cycle:u,parked:false};
        assert(active_role(post)(s,t));
    }
}
proof fn idle_disabled(s:Demand)
    requires s.parked,
    ensures !enabled(active_role(true))(s),!enabled(active_role(false))(s),
{}

proof fn request_service(model:TempPred<Demand>,goal:nat,w:nat,bound:nat)
    requires model.entails(always(lift_action(demand_step()))),
        model.entails(weak_fairness(active_role(true))),model.entails(weak_fairness(active_role(false))),
    ensures model.entails(lift_state(outstanding(goal,w,bound)).leads_to(lift_state(discharged(goal)))),
{
    let p=|n:nat|lift_state(within(goal,w,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=outstanding(goal,w,n);
        let b=within(goal,w,(n-1) as nat);
        let post=dispatch(n,w);
        let act=active_role(post);
        assert forall|s:Demand| #[trigger] a(s) implies enabled(act)(s) by {active_enabled(s,post);}
        assert forall|s:Demand,t:Demand|a(s) && #[trigger] demand_step()(s,t)
            implies (a(t) || b(t)) && (act(s,t) ==> b(t)) by {
            if t.parked {assert(suspend(s,t));}
            else {role_step(s.cycle,t.cycle,goal,w,n);}
        }
        assert(model.entails(weak_fairness(act))) by {if post {} else {}}
        wf1(model,demand_step(),act,a,b);
        let ready=lift_state(a);
        let done=lift_state(discharged(goal));
        let target=lift_state(b);
        entails_implies_leads_to(model,done,target);
        or_leads_to(model,ready,done,target);
        entails_implies_leads_to(model,p(n),ready.or(done));
        leads_to_trans(model,p(n),ready.or(done),target);
    }
    leads_to_rank_step_one(model,p);
    let start=lift_state(outstanding(goal,w,bound));
    let done=lift_state(discharged(goal));
    entails_implies_leads_to(model,start,p(bound));
    leads_to_trans(model,start,p(bound),p(0));
    assert forall|s:Demand| #[trigger] within(goal,w,0)(s) implies discharged(goal)(s) by {
        if !discharged(goal)(s) {stage(s.cycle,goal);}
    }
    entails_implies_leads_to(model,p(0),done);
    leads_to_trans(model,start,p(0),done);
}
}

verus! {
spec fn requested(goal:nat)->StatePred<Demand> {
    |s:Demand|admissible(s) && !s.parked && !resolved(s.cycle) && s.cycle.epoch==goal
}

proof fn every_request(model:TempPred<Demand>,goal:nat)
    requires model.entails(always(lift_action(demand_step()))),
        model.entails(weak_fairness(active_role(true))),model.entails(weak_fairness(active_role(false))),
    ensures model.entails(lift_state(requested(goal)).leads_to(lift_state(discharged(goal)))),
{
    let by_words=|w:nat|lift_state(outstanding(goal,w,13*(13*w+1)));
    let done=lift_state(discharged(goal));
    assert forall|w:nat| #[trigger] model.entails(by_words(w).leads_to(done)) by {
        request_service(model,goal,w,13*(13*w+1));
    }
    leads_to_exists_intro(model,by_words,done);
    let start=lift_state(requested(goal));
    assert forall|e:Execution<Demand>| #[trigger] start.satisfied_by(e)
        implies tla_exists(by_words).satisfied_by(e) by {
        let s=e.head().cycle;
        let w=s.work.tour.words;
        let k=packet::task_rank(s.work.task);
        scan::route_bound(s.work.tour);
        assert(k<=12);
        assert(k*(13*w+1)+13*w<=13*(13*w+1)) by(nonlinear_arith) requires k<=12;
        assert(by_words(w).satisfied_by(e));
    }
    entails_implies_leads_to(model,start,tla_exists(by_words));
    leads_to_trans(model,start,tla_exists(by_words),done);
}
}
