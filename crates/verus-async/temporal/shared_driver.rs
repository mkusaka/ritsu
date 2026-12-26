// Track one notification from selection until a claim, terminal
// publication or withdrawal of the last registered observer.
include!("../proofs/shared_driver.rs");
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;

verus! {
enum Phase { Busy, Assigned, Claimed, Finished, Vacant }
struct Duty {
    phase:Phase,
    issued:nat,
    live:nat,
}
spec fn accounted(s:Duty)->bool {
    s.live<=s.issued<=u64::MAX
}
spec fn settled(s:Duty)->bool {
    s.phase==Phase::Claimed || s.phase==Phase::Finished || s.phase==Phase::Vacant
}

spec fn score(s:Duty)->nat {
    if settled(s) {0}
    else {(u64::MAX-s.issued+s.live+if s.phase==Phase::Busy {2int} else {1int}) as nat}
}

spec fn serve()->ActionPred<Duty> {
    |s:Duty,t:Duty|accounted(s) && !settled(s) && (
        (s.phase==Phase::Busy && (t==Duty{phase:Phase::Assigned,..s}
            || t==Duty{phase:Phase::Finished,..s}))
        || (s.phase==Phase::Assigned && (t==Duty{phase:Phase::Claimed,..s}
            || (s.live>0 && t.issued==s.issued && (t.live+1==s.live
                || (cfg!(replenish_selected_control) && t.live==s.live))
                && (t.phase==Phase::Assigned || t.phase==Phase::Vacant))))
    )
}

spec fn relay_next()->ActionPred<Duty> {
    |s:Duty,t:Duty|serve()(s,t) || (t.phase==s.phase && (
        (s.issued<u64::MAX && t.issued==s.issued+1 && t.live==s.live+1)
        || (t.issued==s.issued && t.live<=s.live)
    ))
}

proof fn service_reduces(s:Duty,t:Duty)
    requires accounted(s),!settled(s),relay_next()(s,t),
    ensures accounted(t),score(t)<=score(s),serve()(s,t) ==> score(t)<score(s),
{}

// The caller handles an exhausted ID space as a failure. A successful
// subscribe assigns the old counter and cannot buy another rank unit.
fn subscribe(next:&mut u64,Ghost(s):Ghost<Duty>)->(out:(u64,Ghost<Duty>))
    requires accounted(s),s.issued==*old(next),s.issued<u64::MAX,
    ensures out.0==*old(next),*final(next)==out.0+1,out.1@.issued==*final(next),
        out.1@.live==s.live+1,out.1@.phase==s.phase,accounted(out.1@),
        relay_next()(s,out.1@),score(out.1@)==score(s),
{
    let id=*next;
    *next=id.checked_add(1).unwrap();
    let ghost t=Duty{issued:s.issued+1,live:s.live+1,..s};
    (id,Ghost(t))
}

fn selected_turn<W>(relay:&mut Observers<W>,id:u64,incoming:Option<W>,first:Option<u64>,
        Ghost(s):Ghost<Duty>)->(out:(Option<W>,Option<W>,Ghost<Duty>))
    requires old(relay).valid(),old(relay).selected==Some(id),
        accounted(s),s.phase==Phase::Assigned,s.live>0,
        candidate(old(relay).waiting@.remove(id),first),
    ensures final(relay).valid(),serve()(s,out.2@),score(out.2@)<score(s),
        incoming.is_some() ==> out.2@.phase==Phase::Claimed && final(relay).active(id),
        incoming.is_none() ==> final(relay).selected!=Some(id),
        out.2@.phase==Phase::Vacant ==> empty(final(relay).waiting@) && final(relay).selected.is_none(),
        out.2@.phase==Phase::Assigned ==> out.1.is_some() && final(relay).selected.is_some(),
{
    match incoming {
        Some(waker)=>{
            let (won,prior)=relay.drive(id,waker);
            assert(won);
            let ghost t=Duty{phase:Phase::Claimed,..s};
            proof {service_reduces(s,t);}
            (prior,None,Ghost(t))
        },
        None=>{
            let (prior,next)=relay.leave(id,first);
            let ghost stage=if next.is_some() {Phase::Assigned} else {Phase::Vacant};
            let ghost t=Duty{phase:stage,live:(s.live-1) as nat,..s};
            proof {service_reduces(s,t);}
            (prior,next,Ghost(t))
        },
    }
}


// Wake on a polling driver selects that same ID. A repeated wake may
// coalesce with an existing assignment. Either way Pending retains it.
fn busy_signal<W>(relay:&mut Observers<W>,owner:u64,first:Option<u64>,finished:bool,
        Ghost(s):Ghost<Duty>)->(out:(Option<W>,Ghost<Duty>))
    requires old(relay).valid(),old(relay).active(owner),candidate(old(relay).waiting@,first),
        accounted(s),s.phase==Phase::Busy,
    ensures final(relay).valid(),final(relay).notified,final(relay).selected==Some(owner),
        out.0.is_some()==!old(relay).notified,
        serve()(s,out.1@),score(out.1@)<score(s),
        out.1@.phase==if finished {Phase::Finished} else {Phase::Assigned},
{
    let wake=relay.signal(first);
    let ghost t=Duty{phase:if finished {Phase::Finished} else {Phase::Assigned},..s};
    proof {
        if !old(relay).notified {
            assert(old(relay).waiting@.contains_key(owner));
            assert(!empty(old(relay).waiting@));
        }
        service_reduces(s,t);
    }
    (wake,Ghost(t))
}

proof fn eventual_turn(model:TempPred<Duty>)
    requires model.entails(always(lift_action(relay_next()))),
        model.entails(weak_fairness(serve())),
    ensures model.entails(lift_state(|s:Duty|accounted(s))
        .leads_to(lift_state(|s:Duty|settled(s)))),
{
    let within=|n:nat| |s:Duty| settled(s) || (accounted(s) && score(s)<=n);
    let p=|n:nat|lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let b=within((n-1) as nat);
        let active=|s:Duty|within(n)(s) && !b(s);
        assert forall|s:Duty| #[trigger] active(s) implies enabled(serve())(s) by {
            if s.phase==Phase::Busy {
                assert(serve()(s,Duty{phase:Phase::Assigned,..s}));
            } else {
                assert(serve()(s,Duty{phase:Phase::Claimed,..s}));
            }
        }
        assert forall|s:Duty,t:Duty|active(s) && #[trigger] relay_next()(s,t)
            implies (active(t) || b(t)) && (serve()(s,t) ==> b(t)) by {
            service_reduces(s,t);
        }
        wf1(model,relay_next(),serve(),active,b);
        entails_implies_leads_to(model,lift_state(b),lift_state(b));
        or_leads_to(model,lift_state(active),lift_state(b),lift_state(b));
        entails_implies_leads_to(model,p(n),lift_state(active).or(lift_state(b)));
        leads_to_trans(model,p(n),lift_state(active).or(lift_state(b)),lift_state(b));
    }
    leads_to_rank_step_one(model,p);
    let bound=u64::MAX as nat+2;
    let start=lift_state(|s:Duty|accounted(s));
    let end=lift_state(|s:Duty|settled(s));
    entails_implies_leads_to(model,start,p(bound));
    leads_to_trans(model,start,p(bound),p(0));
    entails_implies_leads_to(model,p(0),end);
    leads_to_trans(model,start,p(0),end);
}
}
