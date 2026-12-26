// At the epoch whose owner observes the cancellation store, the
// Claimed step may resolve or stutter. It cannot issue another poll.
verus! {
pub open spec fn after_stop(cut:nat)->spec_fn(Cycle,Cycle)->bool {
    |s:Cycle,t:Cycle|turn_step()(s,t) && (s.epoch!=cut || s.work.task.phase!=Abort::Claimed
        || t==s || t.work.task.phase==Abort::Cleaning || cfg!(resume_after_stop_control))
}

pub proof fn epoch_ceiling(s:Cycle,t:Cycle,cut:nat)
    requires valid_cycle(s),s.epoch<=cut,after_stop(cut)(s,t),
    ensures valid_cycle(t),t.epoch<=cut,
{}
}
