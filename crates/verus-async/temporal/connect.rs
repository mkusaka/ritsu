// Each attempt has a limit of its own, so one that has passed takes an address off those left.
// Fair service means timer delivery while waiting and repoll when due.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
include!("../../ritsu/proofs/shared/attempt.rs");

verus! {
#[cfg(reset_due_control)]
spec fn tick(s:Attempt,t:Attempt)->bool {s.left>0 && t==Attempt{due:!s.due,..s}}
#[cfg(not(reset_due_control))]
spec fn tick(s:Attempt,t:Attempt)->bool {
    s.left>0 && !s.due && t==Attempt{due:true,..s}
}
spec fn drive()->ActionPred<Attempt> {
    |s:Attempt,t:Attempt|tick(s,t) || (s.due && observed(s,t,false,false))
        || (s.left==0 && t==s)
}
spec fn step()->ActionPred<Attempt> {
    |s:Attempt,t:Attempt|s==t || drive()(s,t) || (exists|r:bool,b:bool|observed(s,t,r,b))
        || t.left==0
}
spec fn budget(s:Attempt)->nat {
    if s.left==0 {0} else if s.due {(2*s.left-1) as nat} else {2*s.left}
}
spec fn within(n:nat)->StatePred<Attempt> {
    |s:Attempt|budget(s)<=n
}

proof fn enabled_attempt(s:Attempt)
    ensures enabled(drive())(s),
{
    if s.left==0 {assert(drive()(s,s));}
    else if s.due {assert(drive()(s,Attempt{left:(s.left-1) as nat,due:false}));}
    else {assert(drive()(s,Attempt{due:true,..s}));}
}

proof fn account(s:Attempt,t:Attempt)
    requires step()(s,t), s.left>0,
    ensures budget(t)<=budget(s), drive()(s,t) ==> budget(t)<budget(s),
{
    if !drive()(s,t) && s!=t && t.left>0 {
        let (r,b)=choose|r:bool,b:bool|observed(s,t,r,b);
    }
}

proof fn eventual_stop(model:TempPred<Attempt>,count:nat)
    requires model.entails(always(lift_action(step()))),model.entails(weak_fairness(drive())),
    ensures model.entails(lift_state(within(2*count)).leads_to(lift_state(within(0)))),
        forall|s:Attempt| #[trigger] within(2*count)(s)==(s.left<=count),
        forall|s:Attempt| #[trigger] within(0)(s)==(s.left==0),
{
    let p=|n:nat|lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within(n);
        let b=within((n-1) as nat);
        assert forall|s:Attempt| #[trigger] a(s) implies enabled(drive())(s) by {
            enabled_attempt(s);
        }
        assert forall|s:Attempt,t:Attempt|a(s) && #[trigger] step()(s,t)
            implies a(t) && (drive()(s,t) ==> b(t)) by {
            if s.left>0 {account(s,t);}
        }
        wf1(model,step(),drive(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(2*count).leads_to(p(0))));
}
}
fn main() {}
