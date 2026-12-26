// Keep a physical scan witness only while the task has a resident
// ticket. A failed CAS or an unrelated shard visit can be a real
// worker step even though the coarse task phase stutters.
verus! {
pub struct Work {
    pub task:Task,
    pub tour:Tour,
}
pub open spec fn aligned(s:Work)->bool {
    &&& legal(s.task.phase) && routed(s.tour)
    &&& match s.task.phase {
        Abort::Published(n)=>!s.tour.search.selected && s.tour.search.ahead==n,
        _=>s.tour.search.selected,
    }
}
pub open spec fn work_rank(s:Work)->nat {
    task_rank(s.task)*(13*s.tour.words+1)+if cfg!(ignore_visit_control) {0nat} else {turns(s.tour)}
}
pub open spec fn serves()->spec_fn(Work,Work)->bool {
    |s:Work,t:Work| {
        &&& aligned(s) && aligned(t) && s.tour.words==t.tour.words
        &&& step_task()(s.task,t.task)
        &&& if s.task.phase is Published {visit()(s.tour,t.tour)}
            else {s.task!=t.task || (s.task.phase==Abort::Taken && s==t)}
    }
}
pub open spec fn execute()->spec_fn(Work,Work)->bool {
    |s:Work,t:Work|s==t || serves()(s,t)
}

pub proof fn observed(s:Work)
    requires aligned(s),
    ensures (work_rank(s)==0)==(s.task.phase==Abort::Taken),
{
    route_bound(s.tour);
    if task_rank(s.task)>0 {
        let k=task_rank(s.task);
        let w=s.tour.words;
        assert(k*(13*w+1)>0) by(nonlinear_arith) requires k>0;
    }
}

pub proof fn work_descent(s:Work,t:Work)
    requires serves()(s,t),s.task.phase!=Abort::Taken,
    ensures work_rank(t)<work_rank(s),
{
    if s.task==t.task {
        advance_tour(s.tour,t.tour);
    } else {
        let a=task_rank(s.task);
        let b=task_rank(t.task);
        let w=s.tour.words;
        assert(a>b);
        route_bound(t.tour);
        assert(b*(13*w+1)+13*w<a*(13*w+1)) by(nonlinear_arith) requires a>b;
    }
}
}
