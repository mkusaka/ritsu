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
    // The final predicate need agree with zero rank only on legal
    // transitions. No initial upper bound on work is needed.
    pub proof fn settle(self,model:TempPred<S>,begin:StatePred<S>,finish:StatePred<S>)
        requires self.valid(),model.entails(always(lift_action(self.next))),
            forall|r:R| #[trigger] model.entails(weak_fairness(self.duty(r))),
            forall|s:S,t:S| #[trigger] (self.next)(s,t) ==>
                (finish(s)==((self.rank)(s)==0)) && (finish(t)==((self.rank)(t)==0)),
        ensures model.entails(lift_state(begin).leads_to(always(lift_state(finish)))),
    {
        let p=|n:nat|lift_state(self.below(n));
        assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
            self.serve_current(model,n);
        }
        leads_to_rank_step_one(model,p);
        let live=lift_state(begin);
        let done=lift_state(finish);
        let step=lift_action(self.next);
        assert forall|e:Execution<S>| #[trigger] step.satisfied_by(e) implies
            p(0).implies(done).satisfied_by(e) by {}
        always_weaken(model,step,p(0).implies(done));
        always_implies_to_leads_to(model,p(0),done);
        assert forall|n:nat| #[trigger] model.entails(p(n).leads_to(done)) by {
            assert(model.entails(p(n).leads_to(p(0))));
            leads_to_trans(model,p(n),p(0),done);
        }
        leads_to_exists_intro(model,p,done);
        assert forall|e:Execution<S>| #[trigger] live.satisfied_by(e) implies
            tla_exists(p).satisfied_by(e) by {assert(p((self.rank)(e.head())).satisfied_by(e));}
        entails_implies_leads_to(model,live,tla_exists(p));
        leads_to_trans(model,live,tla_exists(p),done);
        assert forall|e:Execution<S>| #[trigger] step.satisfied_by(e) implies
            done.and(step).implies(later(done)).satisfied_by(e) by {}
        always_weaken(model,step,done.and(step).implies(later(done)));
        leads_to_stable(model,step,live,done);
    }

}
}
