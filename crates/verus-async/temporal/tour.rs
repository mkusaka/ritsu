// Fair service may advance another shard. It need not serve the
// target's own word until reaching that word in the cyclic order.
include!("probe.rs");
include!("../proofs/shared/probe_tour.rs");

verus! {
spec fn route_step()->ActionPred<Tour> {
    |s:Tour,t:Tour|s==t || visit()(s,t)
}
spec fn scan()->ActionPred<Tour> {
    |s:Tour,t:Tour|visit()(s,t) || (s.search.selected && s==t)
}
spec fn progress(words:nat,n:nat)->StatePred<Tour> {
    |s:Tour|routed(s) && s.words==words && turns(s)<=n
}

proof fn can_scan(s:Tour)
    requires routed(s),
    ensures enabled(scan())(s),
{
    if s.search.selected {assert(scan()(s,s));return;}
    let p=s.search;
    let t=if p.ahead==0 {Search{selected:true,..p}} else {
        Search{ahead:(p.ahead-1) as nat,depth:(p.depth-1) as nat,selected:false}
    };
    assert(scan()(s,Tour{search:t,..s}));
}

proof fn eventually_selected(model:TempPred<Tour>,words:nat)
    requires model.entails(always(lift_action(route_step()))),model.entails(weak_fairness(scan())),
    ensures model.entails(lift_state(progress(words,13*words)).leads_to(lift_state(progress(words,0)))),
        forall|s:Tour| #[trigger] progress(words,13*words)(s)==(routed(s) && s.words==words),
        forall|s:Tour| #[trigger] progress(words,0)(s)==(routed(s) && s.words==words && s.search.selected),
{
    let p=|n:nat|lift_state(progress(words,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=progress(words,n);
        let b=progress(words,(n-1) as nat);
        assert forall|s:Tour| #[trigger] a(s) implies enabled(scan())(s) by {
            can_scan(s);
        }
        assert forall|s:Tour,t:Tour|a(s) && #[trigger] route_step()(s,t)
            implies a(t) && (scan()(s,t) ==> b(t)) by {
            if visit()(s,t) {advance_tour(s,t);}
        }
        wf1(model,route_step(),scan(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(13*words).leads_to(p(0))));
    assert forall|s:Tour|routed(s) implies #[trigger] turns(s)<=13*s.words &&
        (turns(s)==0)==s.search.selected by {route_bound(s);}
}
}
