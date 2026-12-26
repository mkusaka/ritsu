include!("worker_turn.rs");
include!("../proofs/shared/worker_stop.rs");

verus! {
spec fn under(cut:nat)->StatePred<Cycle> {
    |s:Cycle|valid_cycle(s) && s.epoch<=cut
}
spec fn joined()->StatePred<Cycle> {
    |s:Cycle|valid_cycle(s) && s.work.task.phase==Abort::Taken
}

proof fn cancelled_turn(model:TempPred<Cycle>,cut:nat)
    requires model.entails(lift_state(under(cut))),
        model.entails(always(lift_action(after_stop(cut)))),
        model.entails(weak_fairness(turn_service())),
    ensures model.entails(always(lift_state(under(cut)))),
        model.entails(lift_state(reached(0)).leads_to(lift_state(joined()))),
{
    assert forall|s:Cycle,t:Cycle|under(cut)(s) && #[trigger] after_stop(cut)(s,t)
        implies under(cut)(t) by {epoch_ceiling(s,t,cut);}
    init_invariant(model,under(cut),after_stop(cut),under(cut));
    always_weaken(model,lift_action(after_stop(cut)),lift_action(turn_step()));
    any_epoch(model,cut+1);
    let a=lift_state(reached(0));
    let b=lift_state(reached(cut+1));
    let c=lift_state(joined());
    always_weaken(model,lift_state(under(cut)),b.implies(c));
    always_weaken(model,lift_state(under(cut)),a.implies(a));
    leads_to_weaken(model,a,b,a,c);
}
}
