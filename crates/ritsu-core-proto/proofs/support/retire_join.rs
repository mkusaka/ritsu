//! Compose task-cell retirement with external runtime shutdown at the roll seam.
use super::{closing, progress::Duties};
use std::mem;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;

verus! {

pub assume_specification<T>[std::mem::replace](slot: &mut T, value: T) -> (out: T)
    ensures out == *old(slot), *final(slot) == value;

// Only a right holder can execute these storage cuts. The existing
// task_rights root proves which holder owns the cell for each atomic step.
enum Stage { Future, Empty, Output }
fn clear(stage: &mut Stage, Ghost(c): Ghost<Cut>)
    requires *old(stage) is Future, good(c), c.task is Destroy,
    ensures *final(stage) is Empty,
        next(c,Cut { task: Task::Publish, futures_disposed: 1, who: Who::Cleanup, ..c }),
/* CLEAR */

fn take(stage: &mut Stage, Ghost(c): Ghost<Cut>) -> (out: Stage)
    requires *old(stage) is Output, good(c), c.task is Dispose,
    ensures out is Output, *final(stage) is Empty,
        next(c,Cut { task: Task::Done, outputs_disposed: 1, who: Who::JoinOrDiscard, ..c }),
/* TAKE */

struct Running { stage: Stage, unlisted: bool }
struct Finished { }
impl Running {
    fn retired(&self)
        requires self.stage is Output, !self.unlisted,
    { }
    fn unlist(&mut self, _: ())
        requires old(self).stage is Output, !old(self).unlisted,
        ensures final(self).stage is Output, final(self).unlisted,
    { self.unlisted = true; }
    fn finish(&self) -> Finished
        requires self.stage is Output, self.unlisted,
    { Finished {} }
    fn publish(&mut self, output: Stage, Ghost(c): Ghost<Cut>)
        requires old(self).stage is Empty, !old(self).unlisted, output is Output, good(c), c.task is Publish,
        ensures final(self).stage is Output, final(self).unlisted,
            next(c,Cut { task: Task::Dispose, who: Who::Publish, ..c }),
    /* PUBLISH */
}

// Counts describe runtime dispositions, not destructors in a caller that
// has received a result. Done is absorbing for the selected task identity.
ghost enum Task { Destroy, Publish, Dispose, Done }
ghost enum Who { Cleanup, Publish, JoinOrDiscard, Depart, Report, Idle }
ghost struct Cut {
    task: Task,
    futures_disposed: nat,
    outputs_disposed: nat,
    workers: nat,
    listed: nat,
    returned: bool,
    who: Who,
}
spec fn task_cost(t: Task) -> nat {
    match t { Task::Destroy => 3, Task::Publish => 2, Task::Dispose => 1, Task::Done => 0 }
}
spec fn good(c: Cut) -> bool {
    &&& c.futures_disposed == if c.task is Destroy { 0nat } else { 1nat }
    &&& c.outputs_disposed == if c.task is Done { 1nat } else { 0nat }
    &&& c.returned ==> c.workers == 0 && c.listed == 0
}
spec fn rank(c: Cut) -> nat {
    task_cost(c.task) + c.workers + c.listed + if c.returned { 0nat } else { 1nat }
}
spec fn owner(c: Cut) -> Who {
    match c.task {
        Task::Destroy => Who::Cleanup, Task::Publish => Who::Publish, Task::Dispose => Who::JoinOrDiscard,
        Task::Done => if c.workers > 0 || c.listed > 0 { Who::Depart }
            else if !c.returned { Who::Report } else { Who::Idle },
    }
}
spec fn next(a: Cut,b: Cut) -> bool {
    &&& good(a) && good(b)
    &&& match b.who {
        Who::Cleanup => a.task is Destroy && b == Cut { task: Task::Publish, futures_disposed: 1, who: b.who, ..a },
        Who::Publish => a.task is Publish && b == Cut { task: Task::Dispose, who: b.who, ..a },
        Who::JoinOrDiscard => a.task is Dispose && b == Cut { task: Task::Done, outputs_disposed: 1, who: b.who, ..a },
        Who::Depart => b.workers <= a.workers && b.listed <= a.listed &&
            b.workers + b.listed < a.workers + a.listed && b == Cut { workers: b.workers, listed: b.listed, who: b.who, ..a },
        Who::Report => a.workers == 0 && a.listed == 0 && b == Cut { returned: true, who: b.who, ..a },
        Who::Idle => b == Cut { who: b.who, ..a },
    }
}
spec fn duties() -> Duties<Cut, Who> {
    Duties { next: |a:Cut,b:Cut| next(a,b), service: |a:Cut,b:Cut| b.who == owner(a),
        role: |a:Cut| owner(a), rank: |a:Cut| rank(a) }
}

// For a live handle JoinOrDiscard is a fair consuming observation; for an
// abandoned handle it is the unique runtime drop. Fairness of Depart names
// worker retirement and foreign roll release (core_delivery::shutdown).
proof fn retire_join(model: TempPred<Cut>)
    requires model.entails(always(lift_action(duties().next))),
        forall|r: Who| #[trigger] model.entails(weak_fairness(duties().duty(r))),
    ensures model.entails(lift_state(|s:Cut| s.task is Destroy)
        .leads_to(always(lift_state(|s:Cut| s.task is Done && s.returned && good(s))))),
{
    let d = duties();
    assert forall|a: Cut| #[trigger] enabled(d.service)(a) by {
        assert((d.service)(a,Cut { who: owner(a), ..a }));
    }
    assert(d.valid());
    d.settle(model, |s:Cut| s.task is Destroy,
        |s:Cut| s.task is Done && s.returned && good(s));
}

// Retirement announcements classify all external workers as departed or
// stuck. The native end function passes the stuck list unchanged. Runtime
// departure is not necessarily OS-thread exit when a deadline exists.
fn account<D: closing::Rolls>(rolls: &D, stuck: &[usize], Ghost(c): Ghost<Cut>) -> (r: Result<(),usize>)
    requires good(c), stuck@.len() == c.workers,
        (c.listed == 0) == (forall|i:int| 0 <= i < rolls.sizes()@.len() ==> rolls.sizes()@[i] == 0),
    ensures r.is_ok() ==> next(c,Cut { returned: true, who: Who::Report, ..c }),
{
    closing::account(rolls, stuck)
}
}
