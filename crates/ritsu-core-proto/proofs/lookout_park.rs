//! Induction at the gate. A rest wait can be outstanding until the signaller
//! requests a wake (before unlock); a requested wake can take time to run.
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/runtime/arming.rs"]
mod arming;
use arming::{waiting_work, Action, Cadence, State, Work, FAST_MS, SLOW_MS};
fn main() {}

verus! {
spec fn covered(s: &State, n: usize, waiting: bool, requested: bool) -> bool {
    &&& n > 0
    &&& s.sleepers <= n
    &&& s.quiet ==> s.sleepers == n
    &&& s.resting ==> s.quiet && !s.stopped
    &&& waiting && !requested ==> s.resting
}

fn start(n: usize) -> (s: State)
    requires n > 0,
    ensures covered(&s, n, false, false),
{
    State::new()
}

enum Step { Enter, Leave, Look, Stop }

fn advance(s: &mut State, before: &[u32], now: &[u32], step: Step,
           Ghost(waiting): Ghost<bool>, Ghost(requested): Ghost<bool>) -> (signal: bool)
    requires
        covered(old(s), now.len(), waiting, requested),
        before.len() == now.len(),
        step is Enter ==> old(s).sleepers < now.len(),
        step is Leave ==> old(s).sleepers > 0,
        step is Look ==> !old(s).resting,
    ensures
        covered(final(s), now.len(),
            if step is Look { final(s).resting } else { waiting },
            if step is Look { false } else { requested || signal }),
        final(s).sleepers == 0 && !(step is Look) && waiting ==> requested || signal,
        final(s).sleepers == 0 ==> !final(s).resting,
        old(s).stopped ==> final(s).stopped,
{
    match step {
        Step::Enter => { s.enter(); false },
        Step::Leave => s.leave(),
        Step::Stop => { s.stop(); true },
        Step::Look => {
            let action = s.look(before, now);
            assert(action is Collect ==> s.sleepers == 0 && before@ == now@ && !s.stopped);
            assert(action is Rest ==> old(s).quiet && s.sleepers == now.len());
            false
        },
    }
}

// Under the gate, a mixed sample cannot rest. The caller supplies an awake
// worker with a nonempty movable hint. A retry can take the short interval
// at demotion, but cannot chain another short interval outside a hold.
fn mixed_sample(s: &mut State, clock: &mut Cadence, before: &[u32], now: &[u32], worker: usize, hold: u8)
    -> (helped: bool)
    requires
        covered(old(s), now.len(), false, false), !old(s).resting, !old(s).stopped,
        0 < old(s).sleepers < now.len(), before.len() == now.len(), worker < now.len(),
    ensures
        covered(final(s), now.len(), false, false), !final(s).resting, !final(s).stopped,
        final(s).sleepers == old(s).sleepers,
        helped == (before@[worker as int] == now@[worker as int]),
        helped ==> final(clock).left == hold && !final(clock).confirming,
        !helped ==> final(clock).left == if old(clock).left > 0 { old(clock).left - 1 } else { 0 },
        !helped ==> final(clock).confirming == (old(clock).left == 0 && !old(clock).confirming),
{
    let action = s.look(before, now);
    assert(action is Wait);
    let work = waiting_work(before[worker], now[worker], true);
    let helped = match work { Work::Help => true, _ => false };
    clock.sampled(helped, !helped, hold);
    helped
}

// This composes actual production steps, independent of the initial cadence.
// 'stable' is the next observation at the same turn, not a fairness axiom.
fn lasting_work(s: &mut State, clock: &mut Cadence, before: &[u32], stable: &[u32], worker: usize, hold: u8)
    -> (budget: u64)
    requires
        covered(old(s), stable.len(), false, false), !old(s).resting, !old(s).stopped,
        0 < old(s).sleepers < stable.len(), before.len() == stable.len(), worker < stable.len(),
    ensures
        covered(final(s), stable.len(), false, false), !final(s).resting,
        final(clock).left == hold,
        0 < budget <= SLOW_MS + FAST_MS,
        old(clock).left > 1 ==> budget <= 2 * FAST_MS,
{
    let due = clock.millis();
    if mixed_sample(s, clock, before, stable, worker, hold) {
        return due;
    }
    let retry_due = clock.millis();
    let helped = mixed_sample(s, clock, stable, stable, worker, hold);
    assert(helped);
    due + retry_due
}

// A funded head after a find or rearm and its changed-turn confirmation.
// This is requested wait time, not the time for the thief to start the child.
fn held_pair(clock: &mut Cadence, hold: u8) -> (us: u64)
    requires old(clock).left >= 2, old(clock).saved >= 2, old(clock).held_us == arming::HEAD_US,
    ensures us == 900, final(clock).left == hold,
{
    let first = clock.micros();
    clock.sampled(false, true, hold);
    let second = clock.micros();
    assert(second > 100);
    clock.sampled(true, false, hold);
    first + second
}

// A quiet look can demote the last fast interval but cannot disarm an awake
// gate. In the all-awake case a repeated observation still collects I/O.
fn quiet_sample(s: &mut State, clock: &mut Cadence, now: &[u32]) -> (due: u64)
    requires covered(old(s), now.len(), false, false), !old(s).stopped,
        old(s).sleepers < now.len(), old(clock).left <= 1,
    ensures
        covered(final(s), now.len(), false, false), !final(s).resting,
        final(s).sleepers == old(s).sleepers, final(clock).left == 0, due == SLOW_MS,
{
    clock.sampled(false, false, 0);
    let due = clock.millis();
    let action = s.look(now, now);
    assert((action is Collect) == (s.sleepers == 0));
    due
}

fn retry_only(clock: &mut Cadence, hold: u8) -> (due: u64)
    requires old(clock).left == 0, !old(clock).confirming,
    ensures final(clock).left == 0, !final(clock).confirming, due == FAST_MS + SLOW_MS,
{
    clock.sampled(false, true, hold);
    let fast = clock.millis();
    clock.sampled(false, true, hold);
    fast + clock.millis()
}

// Aging is done only after the rest wait and cannot change the gate.
fn rearm(s: &mut State, clock: &mut Cadence, elapsed: u8, hold: u8) -> (signal: bool)
    requires old(s).resting, old(s).sleepers > 0,
    ensures signal, !final(s).resting, final(s).stopped == old(s).stopped,
        final(clock).left <= old(clock).left,
        final(clock).confirming ==> elapsed as int >= SLOW_MS - FAST_MS,
        elapsed >= old(clock).left ==> final(clock).left == 0,
{
    clock.sampled(false, false, hold);
    let signal = s.leave();
    clock.after_rest(elapsed);
    signal
}
}
