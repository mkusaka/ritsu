//! Lookout progress at the gate, sampled turn, and cadence cuts.
#![feature(proc_macro_hygiene)]
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
#[path = "../../ritsu-core-proto/src/runtime/arming.rs"]
mod arming;
use arming::{waiting_work, Action, Cadence, State, Work};
fn main() {}

verus! {
#[derive(PartialEq, Eq)]
enum Phase { Active, Rest, Waking, Stopped }

struct Observation {
    all: bool,
    available: bool, // designated worker is observed awake with movable work in a mixed sample
    turn: u32,
    other_find: bool,
}

impl Observation {
    spec fn hit(self, before: u32) -> bool { self.available && self.turn == before }
    spec fn found(self, before: u32) -> bool { self.hit(before) || self.other_find }
}

enum Event { Idle, Look(Observation), Depart, Age, Resume, Stop }

struct Cut {
    phase: Phase,
    left: nat, // in Rest/Waking this is the logically aged remainder
    quiet: bool,
    before: u32,
    hit: bool, // a confirmation for the designated worker since the chosen origin
    event: Event,
}

spec fn minus(left: nat, elapsed: nat) -> nat { if left > elapsed { (left - elapsed) as nat } else { 0 } }

spec fn frame(s: Cut, t: Cut) -> bool { t == Cut { event: t.event, ..s } }

spec fn next(s: Cut, t: Cut, hold: u8) -> bool {
    match t.event {
        Event::Idle => frame(s, t),
        Event::Look(o) => {
            let rest = o.all && s.quiet;
            let found = o.found(s.before);
            &&& s.phase == Phase::Active
            &&& o.all ==> !o.available && !o.other_find
            &&& t == Cut {
                phase: if rest { Phase::Rest } else { Phase::Active },
                quiet: o.all,
                left: if found { hold as nat } else { minus(s.left, 1) },
                before: o.turn, hit: s.hit || o.hit(s.before), event: t.event,
            }
        },
        Event::Depart => s.phase != Phase::Stopped && t == Cut {
            phase: if s.phase == Phase::Rest { Phase::Waking } else { s.phase },
            quiet: false, event: t.event, ..s
        },
        Event::Age => (s.phase == Phase::Rest || s.phase == Phase::Waking)
            && t.left < s.left && t == Cut { left: t.left, event: t.event, ..s },
        Event::Resume => s.phase == Phase::Waking && t == Cut {
            phase: Phase::Active, quiet: false, event: t.event, ..s
        },
        Event::Stop => t == Cut { phase: Phase::Stopped, left: 0, event: t.event, ..s },
    }
}

// All other workers' decisions can be arbitrary; the designated worker's
// decision and the gate transition come from the actual sample functions.
fn sample(g: &mut State, c: &mut Cadence, before: &[u32], now: &[u32],
          worker: usize, available: bool, other_find: bool, other_retry: bool,
          hold: u8, Ghost(s): Ghost<Cut>) -> (view: Ghost<Cut>)
    requires
        s.phase == Phase::Active, !old(g).resting, !old(g).stopped,
        s.quiet == old(g).quiet, s.left == old(c).left,
        worker < now.len(), now.len() == before.len(), s.before == before@[worker as int],
        (available || other_find || other_retry) ==> 0 < old(g).sleepers < now.len(),
    ensures
        next(s, view@, hold),
        view@.phase == if final(g).resting { Phase::Rest } else { Phase::Active },
        view@.left == final(c).left, view@.quiet == final(g).quiet,
        view@.before == now@[worker as int],
        view@.event == Event::Look(Observation {
            all: old(g).sleepers == now.len(), available, turn: now@[worker as int], other_find,
        }),
{
    let action = g.look(before, now);
    let work = waiting_work(before[worker], now[worker], available);
    let hit = match work { Work::Help => true, _ => false };
    let retry = match work { Work::Retry => true, _ => false };
    c.sampled(hit || other_find, retry || other_retry, hold);
    Ghost(Cut {
        phase: if action is Rest { Phase::Rest } else { Phase::Active },
        quiet: g.quiet, left: c.left as nat, before: now@[worker as int], hit: s.hit || hit,
        event: Event::Look(Observation { all: g.sleepers == now.len(), available,
            turn: now@[worker as int], other_find }),
    })
}

fn depart(g: &mut State, Ghost(s): Ghost<Cut>, Ghost(hold): Ghost<u8>) -> (out: (bool, Ghost<Cut>))
    requires !old(g).stopped, old(g).sleepers > 0, s.phase != Phase::Stopped,
        old(g).resting == (s.phase == Phase::Rest),
    ensures next(s, out.1@, hold), !final(g).resting, !out.1@.quiet, !final(g).quiet,
        out.0 == (s.phase == Phase::Rest),
{
    let signal = g.leave();
    (signal, Ghost(Cut {
        phase: if signal { Phase::Waking } else { s.phase }, quiet: false, event: Event::Depart, ..s
    }))
}

fn stop(g: &mut State, Ghost(s): Ghost<Cut>, Ghost(hold): Ghost<u8>) -> (out: Ghost<Cut>)
    ensures final(g).stopped, !final(g).resting, next(s,out@,hold), out@.phase == Phase::Stopped,
{
    g.stop();
    Ghost(Cut { phase: Phase::Stopped, left: 0, event: Event::Stop, ..s })
}

// Rest ticks are ghost steps as time passes; the executable ages only on wake.
proof fn aging_composes(left: u8, elapsed: nat, extra: nat)
    ensures minus(minus(left as nat, elapsed), extra) == minus(left as nat, elapsed + extra),
        minus(left as nat, elapsed) == minus(left as nat, if elapsed <= u8::MAX { elapsed } else { u8::MAX as nat }),
{}

fn resume(c: &mut Cadence, elapsed: u8, Ghost(s): Ghost<Cut>, Ghost(hold): Ghost<u8>) -> (out: Ghost<Cut>)
    requires s.phase == Phase::Waking, s.left == minus(old(c).left as nat, elapsed as nat),
    ensures next(s, out@, hold), out@.left == final(c).left,
{
    c.after_rest(elapsed);
    Ghost(Cut { phase: Phase::Active, quiet: false, event: Event::Resume, ..s })
}

// The first two policies restrict only the stated tail, not the entire run.
// A lasting stall is observed at one unchanged turn with a spare sleeper;
// shutdown/retirement ends that premise. Waking permits a pending rest wake.
enum Tail { NoFind, Asleep, Stall(u32) }

spec fn domain(p: Tail, s: Cut) -> bool {
    &&& s.left <= u8::MAX
    &&& p is Stall ==> s.phase == Phase::Active || s.phase == Phase::Waking
}

spec fn allowed(p: Tail, s: Cut, t: Cut, h: u8) -> bool {
    &&& next(s,t,h)
    &&& domain(p,s) && domain(p,t)
    &&& match p {
        Tail::NoFind => t.event matches Event::Look(o) ==> !o.found(s.before),
        Tail::Asleep => !(t.event is Depart) && (t.event matches Event::Look(o) ==> o.all),
        Tail::Stall(turn) => t.event matches Event::Look(o) ==> o.available && !o.all && o.turn == turn,
    }
}

spec fn service(p: Tail, h: u8) -> ActionPred<Cut> {
    |s:Cut,t:Cut| allowed(p,s,t,h) && (t.event is Look || t.event is Resume
        || (t.event is Age && s.phase == Phase::Rest))
}

spec fn rank(p: Tail, s: Cut) -> nat {
    match p {
        Tail::NoFind => if s.left == 0 || s.phase == Phase::Stopped { 0 }
            else { 2 * s.left + if s.phase == Phase::Active { 0nat } else { 1nat } },
        Tail::Asleep => match s.phase {
            Phase::Waking => 3, Phase::Active => if s.quiet { 1 } else { 2 }, _ => 0,
        },
        Tail::Stall(turn) => if s.hit { 0 }
            else if s.phase == Phase::Waking { 3 } else if s.before == turn { 1 } else { 2 },
    }
}

proof fn enabled_in_tail(p: Tail, h: u8, s: Cut)
    requires domain(p,s), rank(p,s) > 0,
    ensures enabled(service(p,h))(s),
{
    let t = match s.phase {
        Phase::Active => {
            let o = match p {
                Tail::NoFind => Observation { all: false, available: false, turn: s.before, other_find: false },
                Tail::Asleep => Observation { all: true, available: false, turn: s.before, other_find: false },
                Tail::Stall(turn) => Observation { all: false, available: true, turn, other_find: false },
            };
            Cut { phase: if o.all && s.quiet { Phase::Rest } else { Phase::Active }, quiet: o.all,
                left: if o.found(s.before) { h as nat } else { minus(s.left, 1) }, before: o.turn,
                hit: s.hit || o.hit(s.before), event: Event::Look(o) }
        },
        Phase::Rest => Cut { left: 0, event: Event::Age, ..s },
        Phase::Waking => Cut { phase: Phase::Active, quiet: false, event: Event::Resume, ..s },
        Phase::Stopped => { assert(false); s },
    };
    assert(service(p,h)(s,t));
}

spec fn bounded(p: Tail, n: nat) -> TempPred<Cut> { lift_state(|s: Cut| rank(p,s) <= n) }

// Fair service collapses an advancing clock, scheduled lookout (including
// resumption after a requested wake), and returning callbacks into cuts.
// It does not require any particular sampled worker result to occur.
proof fn settle(model: TempPred<Cut>, p: Tail, h: u8, n: nat)
    requires
        model.entails(always(lift_action(|s:Cut,t:Cut| allowed(p,s,t,h)))),
        model.entails(weak_fairness(service(p,h))),
    ensures model.entails(bounded(p,n).leads_to(always(bounded(p,0)))),
{
    let step = |s:Cut,t:Cut| allowed(p,s,t,h);
    let b = |k:nat| bounded(p,k);
    assert forall|s:Cut,t:Cut| #[trigger] step(s,t) implies
        rank(p,t) <= rank(p,s) && (service(p,h)(s,t) && rank(p,s) > 0 ==> rank(p,t) < rank(p,s)) by {};
    assert forall|k:nat| #![trigger b(k)] k > 0 implies
        model.entails(b(k).leads_to(b((k-1) as nat))) by {
        let a = |s:Cut| domain(p,s) && rank(p,s) == k;
        let z = |s:Cut| rank(p,s) <= (k-1) as nat;
        assert forall|s:Cut| #[trigger] a(s) implies enabled(service(p,h))(s) by {
            enabled_in_tail(p,h,s);
        }
        wf1(model,step,service(p,h),a,z);
        entails_implies_leads_to(model,lift_state(z),lift_state(z));
        or_leads_to(model,lift_state(a),lift_state(z),lift_state(z));
        always_weaken(model,lift_action(step),b(k).implies(lift_state(a).or(lift_state(z))));
        always_implies_to_leads_to(model,b(k),lift_state(a).or(lift_state(z)));
        leads_to_trans(model,b(k),lift_state(a).or(lift_state(z)),lift_state(z));
        assert(lift_state(z) =~= b((k-1) as nat));
    }
    leads_to_rank_step_one(model,b);
    let zero = b(0);
    always_weaken(model,lift_action(step),zero.and(lift_action(step)).implies(later(zero)));
    leads_to_stable(model,lift_action(step),b(n),zero);
}

spec fn done(p: Tail) -> StatePred<Cut> {
    |s:Cut| match p {
        Tail::NoFind => s.left == 0 || s.phase == Phase::Stopped,
        Tail::Asleep => s.phase == Phase::Rest || s.phase == Phase::Stopped,
        Tail::Stall(_) => s.hit,
    }
}

// For any suffix satisfying the premise of the selected property, the
// corresponding conclusion eventually holds and persists in that suffix.
proof fn lookout_progress(model: TempPred<Cut>, p: Tail, h: u8)
    requires
        model.entails(always(lift_action(|s:Cut,t:Cut| allowed(p,s,t,h)))),
        model.entails(weak_fairness(service(p,h))),
    ensures model.entails(eventually(always(lift_state(done(p))))),
{
    let max = 2 * u8::MAX as nat + 1;
    let bound = bounded(p,max);
    let step = lift_action(|s:Cut,t:Cut| allowed(p,s,t,h));
    let goal = lift_state(done(p));
    assert forall|s:Cut| #[trigger] rank(p,s) == 0 <==> done(p)(s) by {
        match p { Tail::NoFind => {}, Tail::Asleep => {}, Tail::Stall(_) => {} }
    }
    temp_pred_equality(bounded(p,0),goal);
    always_weaken(model,step,true_pred().implies(bound));
    always_implies_to_leads_to(model,true_pred(),bound);
    settle(model,p,h,max);
    leads_to_trans(model,true_pred(),bound,always(goal));
    true_leads_to_eventually_always_equality(model,goal);
}
}
