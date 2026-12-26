// A detached task need not have a fair observer. Require separate fair
// service for posting and worker actions only while they own the turn.
include!("worker_stop.rs");

verus! {
spec fn resolved(s:Cycle)->bool {
    s.work.task.phase==Abort::Resolved || s.work.task.phase==Abort::Taken
}
spec fn publisher(s:Cycle)->bool {
    s.work.task.phase==Abort::Captured || s.work.task.phase==Abort::Owed
}
spec fn drive(post:bool)->ActionPred<Cycle> {
    |s:Cycle,t:Cycle|if resolved(s) || publisher(s)!=post {s==t}
        else {turn_service()(s,t)}
}
spec fn local_rank(s:Cycle,goal:nat)->nat {
    if resolved(s) {0nat} else {turn_rank(s,goal)}
}
spec fn before_resolution(goal:nat,words:nat,n:nat)->StatePred<Cycle> {
    |s:Cycle|valid_cycle(s) && s.work.tour.words==words && s.epoch>=goal
        && local_rank(s,goal)<=n
}
spec fn dispatch(n:nat,words:nat)->bool {
    n>=(if cfg!(skip_post_control){12nat} else {11nat})*(13*words+1)
}

proof fn stage(s:Cycle,goal:nat)
    requires valid_cycle(s),s.epoch==goal,!resolved(s),
    ensures local_rank(s,goal)>0,
        dispatch(local_rank(s,goal),s.work.tour.words)==publisher(s),
{
    let w=s.work.tour.words;
    let k=packet::task_rank(s.work.task);
    observed(s.work);
    scan::route_bound(s.work.tour);
    if !publisher(s) {
        assert(k<=10);
        assert(k*(13*w+1)+13*w<11*(13*w+1)) by(nonlinear_arith) requires k<=10;
    } else {
        assert(k>=11);
        assert(k*(13*w+1)>=11*(13*w+1)) by(nonlinear_arith) requires k>=11;
    }
}

proof fn role_step(s:Cycle,t:Cycle,goal:nat,w:nat,n:nat)
    requires n>0,before_resolution(goal,w,n)(s),turn_step()(s,t),
    ensures before_resolution(goal,w,n)(t),
        drive(dispatch(n,w))(s,t) ==> before_resolution(goal,w,(n-1) as nat)(t),
{
    if turn_service()(s,t) {recurring_descent(s,t,goal);}
    if resolved(s) {assert(resolved(t));}
    if local_rank(s,goal)==n {
        assert(!resolved(s) && s.epoch==goal);
        stage(s,goal);
    }
}

proof fn resolve_turn(model:TempPred<Cycle>,goal:nat,w:nat,bound:nat)
    requires model.entails(always(lift_action(turn_step()))),
        model.entails(weak_fairness(drive(true))),model.entails(weak_fairness(drive(false))),
    ensures model.entails(lift_state(before_resolution(goal,w,bound)).leads_to(
        lift_state(before_resolution(goal,w,0)))),
        forall|s:Cycle| #[trigger] before_resolution(goal,w,0)(s)==(valid_cycle(s)
            && s.work.tour.words==w && s.epoch>=goal && (s.epoch>goal || resolved(s))),
{
    let p=|n:nat|lift_state(before_resolution(goal,w,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=before_resolution(goal,w,n);
        let b=before_resolution(goal,w,(n-1) as nat);
        let post=dispatch(n,w);
        let action=drive(post);
        assert forall|s:Cycle| #[trigger] a(s) implies enabled(action)(s) by {
            if resolved(s) || publisher(s)!=post {assert(action(s,s));}
            else {
                enabled_cycle(s);
                let t=choose|t:Cycle|#[trigger] turn_service()(s,t);
                assert(action(s,t));
            }
        }
        assert forall|s:Cycle,t:Cycle|a(s) && #[trigger] turn_step()(s,t)
            implies a(t) && (action(s,t) ==> b(t)) by {role_step(s,t,goal,w,n);}
        assert(model.entails(weak_fairness(action))) by {if post {} else {}}
        wf1(model,turn_step(),action,a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(bound).leads_to(p(0))));
    assert forall|s:Cycle| #[trigger] before_resolution(goal,w,0)(s)==(valid_cycle(s)
            && s.work.tour.words==w && s.epoch>=goal && (s.epoch>goal || resolved(s))) by {
        if valid_cycle(s) && s.epoch==goal && !resolved(s) {stage(s,goal);}
    }
}
}

verus! {
spec fn delivered(goal:nat)->StatePred<Cycle> {
    |s:Cycle|valid_cycle(s) && (s.epoch>=goal || resolved(s))
}

proof fn advance_owner(model:TempPred<Cycle>,goal:nat)
    requires model.entails(always(lift_action(turn_step()))),
        model.entails(weak_fairness(drive(true))),model.entails(weak_fairness(drive(false))),
    ensures model.entails(lift_state(delivered(goal)).leads_to(lift_state(delivered(goal+1)))),
{
    let by_words=|w:nat|lift_state(before_resolution(goal,w,13*(13*w+1)));
    let b=lift_state(delivered(goal+1));
    assert forall|w:nat| #[trigger] model.entails(by_words(w).leads_to(b)) by {
        resolve_turn(model,goal,w,13*(13*w+1));
        let done=lift_state(before_resolution(goal,w,0));
        entails_implies_leads_to(model,done,b);
        leads_to_trans(model,by_words(w),done,b);
    }
    leads_to_exists_intro(model,by_words,b);
    let a=lift_state(at_turn(goal));
    assert forall|e:Execution<Cycle>| #[trigger] a.satisfied_by(e)
        implies tla_exists(by_words).satisfied_by(e) by {
        let s=e.head();
        let w=s.work.tour.words;
        let k=packet::task_rank(s.work.task);
        scan::route_bound(s.work.tour);
        assert(k<=12);
        assert(k*(13*w+1)+13*w<=13*(13*w+1)) by(nonlinear_arith) requires k<=12;
        assert(by_words(w).satisfied_by(e));
    }
    entails_implies_leads_to(model,a,tla_exists(by_words));
    leads_to_trans(model,a,tla_exists(by_words),b);
    entails_implies_leads_to(model,b,b);
    or_leads_to(model,a,b,b);
    entails_implies_leads_to(model,lift_state(delivered(goal)),a.or(b));
    leads_to_trans(model,lift_state(delivered(goal)),a.or(b),b);
}

proof fn owner_progress(model:TempPred<Cycle>,goal:nat)
    requires model.entails(always(lift_action(turn_step()))),
        model.entails(weak_fairness(drive(true))),model.entails(weak_fairness(drive(false))),
    ensures model.entails(lift_state(delivered(0)).leads_to(lift_state(delivered(goal)))),
    decreases goal,
{
    let a=lift_state(delivered(0));
    if goal==0 {entails_implies_leads_to(model,a,a);}
    else {
        let before=(goal-1) as nat;
        owner_progress(model,before);
        advance_owner(model,before);
        leads_to_trans(model,a,lift_state(delivered(before)),lift_state(delivered(goal)));
    }
}

spec fn finished()->StatePred<Cycle> {
    |s:Cycle|valid_cycle(s) && resolved(s)
}

proof fn cancelled_owner(model:TempPred<Cycle>,cut:nat)
    requires model.entails(lift_state(under(cut))),
        model.entails(always(lift_action(after_stop(cut)))),
        model.entails(weak_fairness(drive(true))),model.entails(weak_fairness(drive(false))),
    ensures model.entails(lift_state(delivered(0)).leads_to(lift_state(finished()))),
{
    assert forall|s:Cycle,t:Cycle|under(cut)(s) && #[trigger] after_stop(cut)(s,t)
        implies under(cut)(t) by {epoch_ceiling(s,t,cut);}
    init_invariant(model,under(cut),after_stop(cut),under(cut));
    always_weaken(model,lift_action(after_stop(cut)),lift_action(turn_step()));
    owner_progress(model,cut+1);
    let a=lift_state(delivered(0));
    let b=lift_state(delivered(cut+1));
    let c=lift_state(finished());
    always_weaken(model,lift_state(under(cut)),b.implies(c));
    always_weaken(model,lift_state(under(cut)),a.implies(a));
    leads_to_weaken(model,a,b,a,c);
}
}

verus! {
proof fn stable_progress(model:TempPred<Cycle>,goal:nat)
    requires model.entails(always(lift_action(turn_step()))),
        model.entails(weak_fairness(drive(true))),model.entails(weak_fairness(drive(false))),
    ensures model.entails(lift_state(delivered(0)).leads_to(always(lift_state(delivered(goal))))),
{
    owner_progress(model,goal);
    let a=lift_state(delivered(0));
    let b=lift_state(delivered(goal));
    let next=lift_action(turn_step());
    assert forall|e:Execution<Cycle>| #[trigger] next.satisfied_by(e)
            implies b.and(next).implies(later(b)).satisfied_by(e) by {
        let s=e.head();
        let t=e.head_next();
        assert(turn_step()(s,t));
        if delivered(goal)(s) {assert(delivered(goal)(t));}
    }
    always_weaken(model,next,b.and(next).implies(later(b)));
    leads_to_stable(model,next,a,b);
}

spec fn retain_observer()->ActionPred<Cycle> {
    |s:Cycle,t:Cycle|if s.work.task.phase==Abort::Resolved {turn_service()(s,t)} else {s==t}
}

proof fn join_after_resolution(model:TempPred<Cycle>,cut:nat)
    requires model.entails(lift_state(under(cut))),
        model.entails(always(lift_action(after_stop(cut)))),
        model.entails(weak_fairness(drive(true))),model.entails(weak_fairness(drive(false))),
        model.entails(weak_fairness(retain_observer())),
    ensures model.entails(lift_state(delivered(0)).leads_to(always(lift_state(joined())))),
{
    cancelled_owner(model,cut);
    always_weaken(model,lift_action(after_stop(cut)),lift_action(turn_step()));
    assert forall|s:Cycle| #[trigger] finished()(s) implies enabled(retain_observer())(s) by {
        if s.work.task.phase==Abort::Resolved {
            enabled_cycle(s);
            let t=choose|t:Cycle| #[trigger] turn_service()(s,t);
            assert(retain_observer()(s,t));
        } else {assert(retain_observer()(s,s));}
    }
    assert forall|s:Cycle,t:Cycle|finished()(s) && #[trigger] turn_step()(s,t)
        implies finished()(t) && (retain_observer()(s,t) ==> joined()(t)) by {}
    wf1(model,turn_step(),retain_observer(),finished(),joined());
    let a=lift_state(delivered(0));
    let b=lift_state(joined());
    let next=lift_action(turn_step());
    leads_to_trans(model,a,lift_state(finished()),b);
    always_weaken(model,next,b.and(next).implies(later(b)));
    leads_to_stable(model,next,a,b);
}
}
