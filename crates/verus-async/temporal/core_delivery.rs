// One accepted epoch. A subsequent wake starts another obligation; it
// cannot reset this one's position. No fairness on the selected task.
#![feature(proc_macro_hygiene)]
#[allow(dead_code, unused_attributes)]
#[path = "../../ritsu-core-proto/proofs/task_state.rs"]
mod task;
#[allow(dead_code, unused_attributes)]
#[path = "../../ritsu-core-proto/proofs/closing.rs"]
mod closing;
mod progress { include!("role_progress.rs"); }
use progress::Duties;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
use task::state;
fn main() {}

verus! {
// The label is the input, not an observation that the rank decreased.
// Interruption, preemption, redundant wakes and false returns are Noise.
enum Input { PollReturn, Publish, Tell, Set, Ring, Deliver, Turn, Claim, Cleanup, Noise }
enum Place { InPoll, Hand, Credit, Call, Bell, Kernel, Queue, Selected, Cancel, Covered }
struct Wake { at:Place, ahead:nat, extra:nat, input:Input }

spec fn responsible(p:Place)->Input {
    match p {
        Place::InPoll => Input::PollReturn, Place::Hand => Input::Publish,
        Place::Credit => Input::Tell, Place::Call => Input::Set,
        Place::Bell => Input::Ring, Place::Kernel => Input::Deliver,
        Place::Queue => Input::Turn, Place::Selected => Input::Claim,
        Place::Cancel => Input::Cleanup, Place::Covered => Input::Noise,
    }
}
spec fn wake_rank(w:Wake)->nat {
    let cost:nat = match w.at {
        Place::InPoll => 9, Place::Hand => 8, Place::Credit => 7, Place::Call => 6,
        Place::Bell => 5, Place::Kernel => 4, Place::Queue => 3, Place::Selected => 2,
        Place::Cancel => 1, Place::Covered => 0,
    };
    if w.at is Covered { 0 } else { 10*(w.ahead+w.extra)+cost }
}
spec fn wake_step(s:Wake,t:Wake)->bool {
    // Moving or overtaking may restart delivery. Charge the move and
    // any additional predecessors. No bound on unrelated activity.
    if t.input != responsible(s.at) {
        (t.at == s.at && t.ahead == s.ahead && t.extra == s.extra)
        || (s.at is Queue && t.at is Hand && t.ahead+t.extra < s.ahead+s.extra)
    } else {
        t.extra == s.extra && (match s.at {
            Place::Queue => if s.ahead > 0 {
                t.at is Queue && (t.ahead+1 == s.ahead || cfg!(skip_turn) && t.ahead == s.ahead)
            } else { t.at is Selected && t.ahead == 0 },
            _ => t.ahead == s.ahead && match s.at {
                Place::InPoll => t.at is Hand || t.at is Covered,
                Place::Hand => t.at is Credit || t.at is Queue || t.at is Cancel,
                Place::Credit => t.at is Call || t.at is Queue,
                Place::Call => t.at is Bell || t.at is Queue,
                Place::Bell => t.at is Kernel,
                Place::Kernel => t.at is Queue,
                Place::Selected => t.at is Covered || t.at is Cancel,
                Place::Cancel | Place::Covered => t.at is Covered,
                _ => false,
            },
        })
    }
}
spec fn wake()->Duties<Wake,Input> {
    Duties { next:|s:Wake,t:Wake|wake_step(s,t), service:|s:Wake,t:Wake|t.input == responsible(s.at),
        role:|s:Wake|responsible(s.at), rank:|s:Wake|wake_rank(s) }
}
proof fn delivery(model:TempPred<Wake>)
    requires model.entails(always(lift_action(wake().next))),
        forall|r:Input| #[trigger] model.entails(weak_fairness(wake().duty(r))),
    ensures model.entails(lift_state(|s:Wake|true).leads_to(always(lift_state(|s:Wake|s.at is Covered)))),
{
    let d = wake();
    assert forall|s:Wake| #[trigger] enabled(d.service)(s) by {
        assert((d.service)(s,Wake {input:responsible(s.at),..s}));
    }
    assert(d.valid());
    d.settle(model,|s:Wake|true,|s:Wake|s.at is Covered);
}

// Lift the shared Pause and Begin decisions. A cancel decision still
// owes destruction. A wake accepted in a poll cannot end at that poll's Begin.
fn pending(word:u32,Ghost(s):Ghost<Wake>) -> (keep:bool)
    requires s.at is InPoll, word & state::QUEUED != 0,
    ensures keep && wake_step(s,Wake{at:Place::Hand,input:Input::PollReturn,..s}),
{ state::must_requeue(word) }
fn claim(word:u32,Ghost(s):Ghost<Wake>) -> (cancel:bool)
    requires s.at is Selected, task::may_begin(word),
    ensures wake_step(s,Wake{at:if cancel {Place::Cancel} else {Place::Covered},input:Input::Claim,..s}),
        cancel == (word & state::ABORT != 0),
{ state::must_cancel(word) }

// After E3, project a single sealed roll through W1, the last F1 and
// payment of the outstanding Toll. Other rolls can ring at any time. The
// registration bit refers only to waiters stopped at this roll; once it
// is complete a poll cannot register against it again.
enum Service { Member, PinnedGone, Ring, Other }
struct Drain { roll:closing::Roll<u32>, waiting:bool, owed:bool, input:Service }
spec fn legal(d:Drain)->bool {
    d.roll.valid() && d.roll.ending && (d.roll.complete() && d.waiting ==> d.owed)
}
spec fn empty(d:Drain)->bool {
    d.roll.left == 0 && d.roll.pinned_gone && !d.waiting && !d.owed
    && forall|i:u32| d.roll.live.at(i).is_none()
}
spec fn work(d:Drain)->nat {
    2*(d.roll.left as nat) + (if d.roll.pinned_gone {0nat} else {2nat}) + (if d.owed {1nat} else {0nat})
}
spec fn duty(d:Drain)->Service {
    if d.roll.left > 0 { Service::Member } else if !d.roll.pinned_gone { Service::PinnedGone }
    else if d.owed { Service::Ring } else { Service::Other }
}
spec fn drain_step(a:Drain,b:Drain)->bool {
    &&& legal(a) && legal(b)
    &&& match b.input {
        Service::Member => a.roll.live.size() == b.roll.live.size()
            && a.roll.pinned_gone == b.roll.pinned_gone
            && exists|i:u32| a.roll.live.at(i).is_some() && b.roll.live.at(i).is_none()
                && forall|j:u32| j != i ==> b.roll.live.at(j) == a.roll.live.at(j),
        Service::PinnedGone => !a.roll.pinned_gone && b.roll.pinned_gone && a.roll.live == b.roll.live,
        Service::Ring => a.roll == b.roll && !b.owed && !b.waiting,
        Service::Other => a.roll == b.roll && a.owed == b.owed,
    }
}
spec fn drain()->Duties<Drain,Service> {
    Duties { next:|a:Drain,b:Drain|drain_step(a,b), service:|a:Drain,b:Drain|b.input == duty(a),
        role:|a:Drain|duty(a), rank:|a:Drain|work(a) }
}
proof fn zero(a:Drain)
    requires legal(a),
    ensures empty(a) == (work(a) == 0),
{
    if work(a) == 0 {
        assert forall|i:u32| a.roll.live.at(i).is_none() by {
            if a.roll.live.at(i).is_some() { a.roll.listed(i); }
        }
    }
}
proof fn no_stragglers(model:TempPred<Drain>)
    requires model.entails(always(lift_action(drain().next))),
        forall|r:Service| #[trigger] model.entails(weak_fairness(drain().duty(r))),
    ensures model.entails(lift_state(|a:Drain|true).leads_to(always(lift_state(|a:Drain|empty(a))))),
{
    let d = drain();
    assert forall|a:Drain| #[trigger] enabled(d.service)(a) by {
        assert((d.service)(a,Drain{input:duty(a),..a}));
    }
    assert forall|a:Drain,b:Drain| #[trigger] (d.next)(a,b) implies {
        &&& work(b) <= work(a)
        &&& (d.service)(a,b) && work(a)>0 ==> work(b) < work(a)
        &&& !(d.service)(a,b) && work(a)==work(b) ==> duty(a)==duty(b)
        &&& empty(a) == (work(a) == 0) && empty(b) == (work(b) == 0)
    } by {
        zero(a); zero(b);
        if b.input is Member {
            let i = choose|i:u32| a.roll.live.at(i).is_some() && b.roll.live.at(i).is_none()
                && forall|j:u32| j != i ==> b.roll.live.at(j) == a.roll.live.at(j);
            closing::removed(&a.roll,&b.roll,i);
        } else {
            a.roll.same_count(&b.roll);
        }
    }
    d.settle(model,|a:Drain|true,|a:Drain|empty(a));
}
fn seal(mut roll:closing::Roll<u32>, waiting:bool) -> (out:Drain)
    requires roll.valid(),
    ensures legal(out), out.roll.live == roll.live, out.waiting == waiting,
{
    let toll = roll.end();
    Drain { roll, waiting, owed:toll.0, input:Service::Other }
}
fn ring(a:Drain, waiters:&mut closing::Waiting) -> (b:Drain)
    requires legal(a), a.owed, old(waiters).valid(), a.waiting == old(waiters).registered(),
    ensures drain_step(a,b), b.input is Ring, !final(waiters).registered(),
{
    let _ = waiters.pay();
    Drain { roll:a.roll, waiting:false, owed:false, input:Service::Ring }
}
fn retire_member(a:Drain,i:u32) -> (b:Drain)
    requires legal(a), a.roll.live.at(i).is_some(),
    ensures drain_step(a,b), b.input is Member, b.owed == (a.owed || b.roll.complete()),
{
    let mut roll = a.roll;
    let (_,toll) = roll.leave(i);
    assert(roll.live.at(i).is_none());
    Drain { roll, waiting:a.waiting, owed:a.owed || toll.0, input:Service::Member }
}
fn pinned_gone(a:Drain) -> (b:Drain)
    requires legal(a), !a.roll.pinned_gone,
    ensures drain_step(a,b), b.input is PinnedGone,
{
    let mut roll = a.roll;
    let toll = closing::retirement_toll(&mut roll,true).unwrap();
    Drain { roll, waiting:a.waiting, owed:a.owed || toll.0, input:Service::PinnedGone }
}

// A finite cut after stop: per-roll refusal and abort scans, workers
// still owing an exit, and remaining destruction receipts. The budgets
// include racing admissions until seal; sweeps cannot refill after end.
enum EndInput { Refuse, Scan, Exit, LastClose, Release, Account, Other }
enum End { Sealing, Cancelling, Workers, Driver, Foreign, Report, Returned }
struct Stop { at:End, rolls:nat, slots:nat, workers:nat, tasks:nat, input:EndInput }
spec fn owner(p:End)->EndInput {
    match p {
        End::Sealing => EndInput::Refuse, End::Cancelling => EndInput::Scan,
        End::Workers => EndInput::Exit, End::Driver => EndInput::LastClose,
        End::Foreign => EndInput::Release, End::Report => EndInput::Account,
        End::Returned => EndInput::Other,
    }
}
spec fn end_rank(s:Stop)->nat {
    let tail:nat = match s.at {
        End::Sealing => 6, End::Cancelling => 5, End::Workers => 4,
        End::Driver => 3, End::Foreign => 2, End::Report => 1, End::Returned => 0,
    };
    if s.at is Returned { 0 } else { s.rolls+s.slots+s.workers+s.tasks+tail }
}
spec fn end_step(s:Stop,t:Stop)->bool {
    &&& t.rolls <= s.rolls && t.slots <= s.slots && t.workers <= s.workers && t.tasks <= s.tasks
    &&& if t.input != owner(s.at) { t.at == s.at } else {
        match s.at {
            End::Sealing => (t.at is Sealing && t.rolls < s.rolls) || (t.at is Cancelling && t.rolls == 0),
            End::Cancelling => (t.at is Cancelling && t.slots < s.slots) || (t.at is Workers && t.slots == 0),
            End::Workers => (t.at is Workers && t.workers < s.workers) || (t.at is Driver && t.workers <= 1),
            End::Driver => t.at is Foreign && t.workers == 0,
            End::Foreign => (t.at is Foreign && (t.tasks < s.tasks || cfg!(skip_release))) || (t.at is Report && t.tasks == 0),
            End::Report | End::Returned => t.at is Returned,
        }
    }
}
spec fn end()->Duties<Stop,EndInput> {
    Duties { next:|s:Stop,t:Stop|end_step(s,t), service:|s:Stop,t:Stop|t.input == owner(s.at),
        role:|s:Stop|owner(s.at), rank:|s:Stop|end_rank(s) }
}
proof fn shutdown(model:TempPred<Stop>)
    requires model.entails(always(lift_action(end().next))),
        forall|r:EndInput| #[trigger] model.entails(weak_fairness(end().duty(r))),
    ensures model.entails(lift_state(|s:Stop|true).leads_to(always(lift_state(|s:Stop|s.at is Returned)))),
{
    let d = end();
    assert forall|s:Stop| #[trigger] enabled(d.service)(s) by {
        assert((d.service)(s,Stop {input:owner(s.at),..s}));
    }
    assert(d.valid());
    d.settle(model,|s:Stop|true,|s:Stop|s.at is Returned);
}

fn refuse<T:Clone>(r:&mut closing::Roll<T>,Ghost(s):Ghost<Stop>)
    requires old(r).valid(), s.at is Sealing, s.rolls > 0,
    ensures final(r).refusing, end_step(s,Stop{input:EndInput::Refuse,rolls:(s.rolls-1) as nat,..s}),
{ let _ = r.refuse(); }
fn release<T:Clone>(r:&mut closing::Roll<T>,i:u32,Ghost(s):Ghost<Stop>)
    requires old(r).valid(), old(r).ending, old(r).live.at(i).is_some(),
        s.at is Foreign, s.tasks == old(r).size(),
    ensures end_step(s,Stop{input:EndInput::Release,tasks:final(r).size() as nat,..s}),
{
    proof { old(r).listed(i); }
    let _ = r.leave(i);
}

// With a permanently blocked poll there is no Exit fairness. A finite
// deadline still leads to an answer, not to worker termination. The
// caller uses account, never expiry itself, to determine that answer.
enum Limit { Waiting, Expired, Answered }
proof fn timed(model:TempPred<Limit>, next:ActionPred<Limit>)
    requires model.entails(always(lift_action(next))),
        forall|s:Limit,t:Limit| #[trigger] next(s,t) ==> (!(s is Waiting) ==> !(t is Waiting)),
        model.entails(weak_fairness(|s:Limit,t:Limit|s is Waiting && !(t is Waiting))),
        model.entails(weak_fairness(|s:Limit,t:Limit|!(s is Waiting) && t is Answered)),
    ensures model.entails(lift_state(|s:Limit|s is Waiting).leads_to(lift_state(|s:Limit|s is Answered))),
{
    let p = |s:Limit|s is Waiting;
    let q = |s:Limit|!(s is Waiting);
    let r = |s:Limit|s is Answered;
    let clock = |s:Limit,t:Limit|s is Waiting && !(t is Waiting);
    let report = |s:Limit,t:Limit|!(s is Waiting) && t is Answered;
    assert forall|s:Limit| p(s) implies #[trigger] enabled(clock)(s) by { assert(clock(s,Limit::Expired)); }
    assert forall|s:Limit| q(s) implies #[trigger] enabled(report)(s) by { assert(report(s,Limit::Answered)); }
    wf1(model,next,clock,p,q);
    wf1(model,next,report,q,r);
    leads_to_trans(model,lift_state(p),lift_state(q),lift_state(r));
}
}
