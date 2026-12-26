// An append race can defeat a CAS, but cannot defeat every fair
// attempt to remove the target byte or one of its predecessors.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use vstd::prelude::*;
include!("../proofs/shared/probe_progress.rs");

verus! {
spec fn service()->ActionPred<Search> {
    |s:Search,t:Search|attempt()(s,t) || (s.selected && s==t)
}

spec fn step()->ActionPred<Search> {
    |s:Search,t:Search|s==t || attempt()(s,t)
}

spec fn within(bound:nat)->StatePred<Search> {
    |s:Search|valid(s) && rank(s)<=bound
}

proof fn ready(s:Search)
    requires valid(s),
    ensures enabled(service())(s),
{
    if s.selected {assert(service()(s,s));return;}
    let t=if s.ahead==0 {Search{selected:true,..s}} else {
        Search{ahead:(s.ahead-1) as nat,depth:(s.depth-1) as nat,selected:false}
    };
    assert(service()(s,t));
}

proof fn eventual_receipt(model:TempPred<Search>)
    requires model.entails(always(lift_action(step()))),model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(within(13)).leads_to(lift_state(within(0)))),
        forall|s:Search| #[trigger] within(13)(s)==valid(s),
        forall|s:Search| #[trigger] within(0)(s)==s.selected,
{
    let p=|n:nat|lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within(n);
        let b=within((n-1) as nat);
        assert forall|s:Search| #[trigger] a(s) implies enabled(service())(s) by {
            ready(s);
        }
        assert forall|s:Search,t:Search|a(s) && #[trigger] step()(s,t)
            implies a(t) && (service()(s,t) ==> b(t)) by {
            if attempt()(s,t) {decreases_on_attempt(s,t);}
        }
        wf1(model,step(),service(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(13).leads_to(p(0))));
}
}
fn main() {}
