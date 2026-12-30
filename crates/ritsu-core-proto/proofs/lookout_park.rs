//! Induction at the gate. A rest wait can be outstanding until the signaller
//! requests a wake (before unlock); a requested wake can take time to run.
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/runtime/arming.rs"]
mod arming;
use arming::{Action, State};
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
}
