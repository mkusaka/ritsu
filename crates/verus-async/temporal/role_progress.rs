// Progress via independently fair actions. Only one role is responsible
// for the current service. Other operations can change responsibility
// only by consuming some work. The rank cannot increase.
use vstd::prelude::*;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;

verus! {
#[verifier::reject_recursive_types(S)]
pub struct Duties<S,R> {
    pub next:ActionPred<S>,
    pub service:ActionPred<S>,
    pub role:spec_fn(S)->R,
    pub rank:spec_fn(S)->nat,
}

impl<S,R> Duties<S,R> {
    pub open spec fn valid(self)->bool {
        &&& forall|s:S| #[trigger] enabled(self.service)(s)
        &&& forall|s:S,t:S| #[trigger] (self.next)(s,t) ==> {
            &&& (self.rank)(t)<=(self.rank)(s)
            &&& (self.service)(s,t) && (self.rank)(s)>0 ==> (self.rank)(t)<(self.rank)(s)
            &&& !(self.service)(s,t) && (self.rank)(t)==(self.rank)(s) ==> (self.role)(t)==(self.role)(s)
        }
    }
    pub open spec fn duty(self,r:R)->ActionPred<S>{
        |s:S,t:S|(self.role)(s)==r && (self.service)(s,t)
    }
    pub open spec fn below(self,k:nat)->StatePred<S>{|s:S|(self.rank)(s)<=k}
    spec fn expected(self,r:R,k:nat)->StatePred<S>{
        |s:S|(self.rank)(s)<=k && (self.role)(s)==r
    }

    proof fn serve_role(self,model:TempPred<S>,r:R,k:nat)
        requires self.valid(),k>0,model.entails(always(lift_action(self.next))),
            model.entails(weak_fairness(self.duty(r))),
        ensures model.entails(lift_state(self.expected(r,k)).leads_to(lift_state(self.below((k-1) as nat)))),
    {
        let p=self.expected(r,k);
        let q=self.below((k-1) as nat);
        assert forall|s:S| #[trigger] p(s) implies enabled(self.duty(r))(s) by {
            assert(enabled(self.service)(s));
            let t=choose|t:S| #[trigger] (self.service)(s,t);
            assert(self.duty(r)(s,t));
        }
        wf1(model,self.next,self.duty(r),p,q);
    }

    pub proof fn serve_current(self,model:TempPred<S>,k:nat)
        requires self.valid(),k>0,model.entails(always(lift_action(self.next))),
            forall|r:R| #[trigger] model.entails(weak_fairness(self.duty(r))),
        ensures model.entails(lift_state(self.below(k)).leads_to(lift_state(self.below((k-1) as nat)))),
    {
        let p=lift_state(self.below(k));
        let q=lift_state(self.below((k-1) as nat));
        let parts=|r:R|lift_state(self.expected(r,k));
        assert forall|r:R| #[trigger] model.entails(parts(r).leads_to(q)) by {self.serve_role(model,r,k);}
        leads_to_exists_intro(model,parts,q);
        assert forall|ex:Execution<S>| #[trigger] p.satisfied_by(ex) implies
            tla_exists(parts).satisfied_by(ex) by {assert(parts((self.role)(ex.head())).satisfied_by(ex));}
        entails_implies_leads_to(model,p,tla_exists(parts));
        leads_to_trans(model,p,tla_exists(parts),q);
    }
}
}
