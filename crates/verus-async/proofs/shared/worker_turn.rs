// The epoch counts Pending returns followed by another requested
// poll, independently of whether this future ever returns Ready.
verus! {
pub struct Cycle {
    pub epoch:nat,
    pub work:Work,
}

pub open spec fn valid_cycle(s:Cycle)->bool {
    aligned(s.work) && s.work.task.remaining==0
}
pub open spec fn rearmed(s:Cycle,t:Cycle)->bool {
    &&& s.work.task.phase==Abort::Claimed
    &&& t.epoch==s.epoch+if cfg!(stale_cycle_control) {0nat} else {1nat}
    &&& t.work.tour.words==s.work.tour.words
    &&& match t.work.task.phase {
        Abort::Captured|Abort::Owed|Abort::Published(_)=>true,
        _=>false,
    }
}
pub open spec fn turn_service()->spec_fn(Cycle,Cycle)->bool {
    |s:Cycle,t:Cycle|valid_cycle(s) && valid_cycle(t)
        && ((s.epoch==t.epoch && serves()(s.work,t.work)) || rearmed(s,t))
}
pub open spec fn turn_step()->spec_fn(Cycle,Cycle)->bool {
    |s:Cycle,t:Cycle|s==t || turn_service()(s,t)
}
pub open spec fn turn_rank(s:Cycle,goal:nat)->nat {
    if s.epoch>goal {0nat} else {work_rank(s.work)}
}

pub proof fn recurring_descent(s:Cycle,t:Cycle,goal:nat)
    requires turn_service()(s,t),s.epoch>=goal,
    ensures s.epoch<=t.epoch,
        turn_rank(t,goal)<=turn_rank(s,goal),
        turn_rank(s,goal)>0 ==> turn_rank(t,goal)<turn_rank(s,goal),
{
    if s.epoch==t.epoch && serves()(s.work,t.work) {
        if s.work.task.phase==Abort::Taken {observed(t.work);}
        else {work_descent(s.work,t.work);}
    }
}
}
