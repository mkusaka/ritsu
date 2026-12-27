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
// A completion spends one unit before callbacks. A blocked attempt
// leaves all units for later siblings in this poll. At zero, an
// operation needing budget must not even start the committing step.
pub fn attempt(remaining:u32, completes:bool)->(out:(u32,bool))
    ensures out.1==(remaining==0),
        if completes && !out.1 {out.0+1==remaining} else {out.0==remaining},
{
    if remaining==0 { return (remaining,true); }
    if completes { (charge(remaining).0,false) } else { (remaining,false) }
}

// A callback can attempt more work before the outer operation returns.
// Every nested completion must fit within the post-commit balance.
pub fn reenter(remaining:u32, nested:bool)->(out:(u32,bool))
    requires remaining>0,
    ensures out.1==(remaining==1),
        out.0+1+(if nested && !out.1 {1int} else {0int})==remaining,
{
    let (available,_) = attempt(remaining,true);
    attempt(available,nested)
}

// A poll may encounter an arbitrary number of blocked attempts. It
// visits the whole prefix up to the first exhausted checkpoint. Charge
// only successes or terminal errors, including reentrant completions.
pub fn poll_attempts(events:&[bool],remaining:u32)->(out:(usize,u32,u32))
    ensures out.0<=events.len(),
        out.1+out.2==remaining,
        out.2<=out.0,
        out.0<events.len() ==> out.1==0,
        remaining>events.len() ==> out.0==events.len(),
        (forall|j:int| 0<=j<events.len() ==> !events@[j]) ==> out.2==0,
{
    let mut i=0usize;
    let mut left=remaining;
    let mut spent=0u32;
    while i<events.len()
        invariant i<=events.len(), left+spent==remaining, spent<=i,
            (forall|j:int| 0<=j<events.len() ==> !events@[j]) ==> spent==0,
        decreases events.len()-i,
    {
        let done=events[i];
        let (next,blocked)=attempt(left,done);
        if blocked { return (i,left,spent); }
        left=next;
        if done { spent+=1; }
        i+=1;
    }
    (i,left,spent)
}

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
