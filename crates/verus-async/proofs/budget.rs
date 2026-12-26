use vstd::prelude::*;
include!("../src/budget.rs");
macro_rules! checked {
    (pub fn charge($n:ident: u32) -> (u32, bool) $step:block) => {
        verus! {
            pub fn charge($n: u32) -> (out: (u32, bool))
                ensures out.1 == ($n == 0),
                        out.1 ==> out.0 == 0,
                        !out.1 ==> out.0 + 1 == $n,
            $step
        }
    }
}
budget_steps!(checked);
verus! {
// Progress ranking for a finite cooperative workload, given service of
// every owed repoll. No statement about a poll that never reaches charge.
pub fn progress(work: u32, remaining: u32, quota: u32) -> (turns: u32)
    requires remaining <= quota, quota > 0,
    ensures turns <= work, work > remaining ==> turns > 0,
    decreases work as int * 2 + (if remaining == 0 { 1int } else { 0int }),
{
    if work == 0 { return 0; }
    let (left, yield_now) = charge(remaining);
    if yield_now {
        // Queue service resets the quota. Spend one unit immediately.
        let (next, again) = charge(quota);
        assert(!again);
        1 + progress(work - 1, next, quota)
    } else {
        progress(work - 1, left, quota)
    }
}
}
fn main() {}
