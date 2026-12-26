// Apply the physical rank to one epoch at a time. A requested turn
// reaches a new request or terminal observation under weak fairness.
include!("worker_service.rs");
include!("../proofs/shared/worker_turn.rs");

verus! {
spec fn within_cycle(goal:nat,n:nat)->StatePred<Cycle> {
    |s:Cycle|valid_cycle(s) && s.epoch>=goal && turn_rank(s,goal)<=n
}

proof fn enabled_cycle(s:Cycle)
    requires valid_cycle(s),
    ensures enabled(turn_service())(s),
{
    enabled_work(s.work);
    let u=choose|u:Work| #[trigger] serves()(s.work,u);
    assert(u.task.remaining==0);
    let t=Cycle{work:u,..s};
    assert(turn_service()(s,t));
}

proof fn through_turn(model:TempPred<Cycle>,goal:nat,bound:nat)
    requires model.entails(always(lift_action(turn_step()))),model.entails(weak_fairness(turn_service())),
    ensures model.entails(lift_state(within_cycle(goal,bound)).leads_to(lift_state(within_cycle(goal,0)))),
        forall|s:Cycle| #[trigger] within_cycle(goal,0)(s)==(valid_cycle(s) && s.epoch>=goal
            && (s.epoch>goal || s.work.task.phase==Abort::Taken)),
{
    let p=|n:nat|lift_state(within_cycle(goal,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within_cycle(goal,n);
        let b=within_cycle(goal,(n-1) as nat);
        assert forall|s:Cycle| #[trigger] a(s) implies enabled(turn_service())(s) by {enabled_cycle(s);}
        assert forall|s:Cycle,t:Cycle|a(s) && #[trigger] turn_step()(s,t)
            implies a(t) && (turn_service()(s,t) ==> b(t)) by {
            if turn_service()(s,t) {recurring_descent(s,t,goal);}
        }
        wf1(model,turn_step(),turn_service(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(bound).leads_to(p(0))));
    assert forall|s:Cycle|#[trigger] within_cycle(goal,0)(s)==(valid_cycle(s) && s.epoch>=goal
            && (s.epoch>goal || s.work.task.phase==Abort::Taken)) by {
        if valid_cycle(s) {observed(s.work);}
    }
}
}

verus! {
spec fn reached(goal:nat)->StatePred<Cycle> {
    |s:Cycle|valid_cycle(s) && (s.epoch>=goal || s.work.task.phase==Abort::Taken)
}
spec fn at_turn(goal:nat)->StatePred<Cycle> {
    |s:Cycle|valid_cycle(s) && s.epoch>=goal
}
proof fn advance_epoch(model:TempPred<Cycle>,goal:nat)
    requires model.entails(always(lift_action(turn_step()))),model.entails(weak_fairness(turn_service())),
    ensures model.entails(lift_state(reached(goal)).leads_to(lift_state(reached(goal+1)))),
{
    let by_rank=|n:nat|lift_state(within_cycle(goal,n));
    let done=by_rank(0);
    assert forall|n:nat| #[trigger] model.entails(by_rank(n).leads_to(done)) by {
        through_turn(model,goal,n);
    }
    leads_to_exists_intro(model,by_rank,done);
    assert forall|e:Execution<Cycle>| #[trigger] lift_state(at_turn(goal)).satisfied_by(e)
        implies tla_exists(by_rank).satisfied_by(e) by {
        assert(by_rank(turn_rank(e.head(),goal)).satisfied_by(e));
    }
    let a=lift_state(at_turn(goal));
    let b=lift_state(reached(goal+1));
    entails_implies_leads_to(model,a,tla_exists(by_rank));
    leads_to_trans(model,a,tla_exists(by_rank),done);
    through_turn(model,goal,0);
    entails_implies_leads_to(model,done,b);
    leads_to_trans(model,a,done,b);
    entails_implies_leads_to(model,b,b);
    or_leads_to(model,a,b,b);
    entails_implies_leads_to(model,lift_state(reached(goal)),a.or(b));
    leads_to_trans(model,lift_state(reached(goal)),a.or(b),b);
}

proof fn any_epoch(model:TempPred<Cycle>,requested:nat)
    requires model.entails(always(lift_action(turn_step()))),model.entails(weak_fairness(turn_service())),
    ensures model.entails(lift_state(reached(0)).leads_to(lift_state(reached(requested)))),
    decreases requested,
{
    let a=lift_state(reached(0));
    if requested==0 {entails_implies_leads_to(model,a,a);}
    else {
        let before=(requested-1) as nat;
        any_epoch(model,before);
        advance_epoch(model,before);
        leads_to_trans(model,a,lift_state(reached(before)),lift_state(reached(requested)));
    }
}
}
