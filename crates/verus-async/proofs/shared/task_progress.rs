// Shared by verus-tla and the concrete worker cancellation trace.
verus! {
pub struct Task {
    pub remaining:nat,
    pub phase:Abort,
}
pub open spec fn task_rank(s:Task)->nat {
    if s.phase==Abort::Taken {0}
    else if s.phase==Abort::Resolved {1}
    else {12*s.remaining+rank(s.phase)}
}
pub open spec fn task_post()->spec_fn(Task,Task)->bool {
    |s:Task,t:Task| s.remaining==t.remaining && posting()(s.phase,t.phase)
}
pub open spec fn task_parent()->spec_fn(Task,Task)->bool {
    |s:Task,t:Task| s.remaining==t.remaining && parent()(s.phase,t.phase)
}
// A wake can arrive before or after Pending. It may already have a
// packed byte by the time the owner returns to its next tick.
pub open spec fn repoll(s:Task,t:Task)->bool {
    &&& s.phase==Abort::Claimed && s.remaining>0
    &&& t.remaining+(if cfg!(unbounded_pending_control) {0int} else {1int})==s.remaining
    &&& match t.phase {
        Abort::Captured|Abort::Owed=>true,
        Abort::Published(n)=>n<7,
        _=>false,
    }
}
pub open spec fn task_owner()->spec_fn(Task,Task)->bool {
    |s:Task,t:Task| repoll(s,t)
        || (s.remaining==t.remaining && owner_service()(s.phase,t.phase))
}
pub open spec fn step_task()->spec_fn(Task,Task)->bool {
    |s:Task,t:Task| s==t || task_post()(s,t) || task_owner()(s,t) || task_parent()(s,t)
}
}
