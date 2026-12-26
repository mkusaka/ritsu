// A finite execution in the verus-tla task transition system extracted
// from an arbitrary length receipt history. Only competing appends and
// close operations stutter. A successful removal must lower the rank.
mod service {
    use vstd::prelude::*;
    use super::phase::*;
    include!("../../verus-async/proofs/shared/task_progress.rs");
}
use service::{Task,task_rank,step_task};
verus! {
spec fn point(r:Resume,k:int)->Task {
    let step=if k<r.put-2 {Turn::Claimed}
        else if k==r.put-2 {Turn::Captured}
        else if k==r.put-1 {Turn::Owed}
        else if k<r.take {projected(r.f.q[k].next,r.id)}
        else if k==r.take {Turn::Claimed}
        else if k==r.take+1 {Turn::Cleaning}
        else if k==r.take+2 {Turn::Resolved}
        else {Turn::Taken};
    Task{remaining:if k==r.put-3 {1nat} else {0nat},phase:step}
}

proof fn shifted_receipt(r:Resume,k:int)
    requires resuming(r),r.put<k<=r.take,
    ensures step_task()(point(r,k-1),point(r,k)),
        phase::legal(point(r,k-1).phase),phase::legal(point(r,k).phase),
        task_rank(point(r,k))+ (if pop_change(r.f.ops[k]) {1nat} else {0nat}) ==task_rank(point(r,k-1)),
{
    reveal(linked);
    let f=r.f;
    let i=r.put;
    let b=r.id;
    assert(physical(f,k));
    assert(pending_byte(f,b,i,k-1));
    pending_rank(f,b,i,k-1);
    project_change(f,b,i,k);
    link(f.q[k-1],f.q[k]);
    if k<r.take {
        assert(pending_byte(f,b,i,k));
        pending_rank(f,b,i,k);
        assert(f.ops[k]!=Change::Pop(b));
    }
    assert(point(r,k).phase==receipt_turn(f,b,k));
}

spec fn service_step(r:Resume,k:int)->bool {
    let s=point(r,k-1);
    let t=point(r,k);
    &&& phase::legal(s.phase) && phase::legal(t.phase) && step_task()(s,t)
    &&& task_rank(t)<=task_rank(s)
    &&& (task_rank(t)==task_rank(s))==(r.put<k<=r.take && !pop_change(r.f.ops[k]))
}

proof fn outside_word(r:Resume,k:int)
    requires resuming(r),r.put-3<k<=r.take+3,!(r.put<k<=r.take),
    ensures service_step(r,k),
{
    if k==r.put {
        reveal(linked);
        post_rank(r.f,r.id,r.put);
    }
}

proof fn cancellation_trace(r:Resume)
    requires resuming(r),
    ensures task_rank(point(r,r.put-3))==15,task_rank(point(r,r.take+3))==0,
        forall|k:int|r.put-3<k<=r.take+3 ==> #[trigger] service_step(r,k),
        consumed(r.f,r.put,r.take)<=7,
        r.f.frames[r.old].post[r.id as int].generation==r.retired.generation,
{
    same_payload(r);
    assert forall|k:int|r.put-3<k<=r.take+3 implies #[trigger] service_step(r,k) by {
        if r.put<k<=r.take {shifted_receipt(r,k);} else {outside_word(r,k);}
    }
}
}
