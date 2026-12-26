// A parked future has returned Pending with no outstanding wake.
// Keep the last claim as its projection until a notification starts
// the next epoch or owner-side shutdown enters cleanup.
verus! {
pub struct Demand {
    pub cycle:Cycle,
    pub parked:bool,
}
pub open spec fn admissible(s:Demand)->bool {
    valid_cycle(s.cycle) && (s.parked ==> s.cycle.work.task.phase==Abort::Claimed)
}
pub open spec fn suspend(s:Demand,t:Demand)->bool {
    !s.parked && t.parked && s.cycle==t.cycle
}
pub open spec fn demand_step()->spec_fn(Demand,Demand)->bool {
    |s:Demand,t:Demand|admissible(s) && admissible(t)
        && (s==t || suspend(s,t) || (!t.parked && turn_service()(s.cycle,t.cycle)))
}
pub proof fn parked_exit(s:Demand,t:Demand)
    requires demand_step()(s,t),s.parked,
    ensures s==t || (!t.parked && (rearmed(s.cycle,t.cycle)
        || (s.cycle.epoch==t.cycle.epoch && t.cycle.work.task.phase==Abort::Cleaning))),
{}
}
