// One never-reused child key. Pop and budget deferral leave the same
// exclusive ready entry. Begin consumes it at the flag-clearing swap.
use vstd::prelude::*;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;

verus! {
enum Entry { Empty, Owed, Queued }
struct Child {
    live:bool,
    polling:bool,
    queued:bool,
    entry:Entry,
    requested:nat,
    covered:nat,
}

spec fn valid(s:Child)->bool {
    &&& s.covered<=s.requested
    &&& !s.live ==> !s.polling
    &&& s.live ==> (s.queued==(s.entry!=Entry::Empty)
        && s.queued==(s.covered<s.requested))
}

enum Action { Wake, Publish, Begin, Pending, Finish, Remove, Skip }
spec fn allowed(s:Child,a:Action)->bool {
    match a {
        Action::Wake=>true,
        Action::Publish=>s.entry==Entry::Owed,
        Action::Begin=>s.entry==Entry::Queued && !s.polling
            && (s.live || cfg!(poll_removed_control)),
        Action::Pending|Action::Finish=>s.polling,
        Action::Remove=>s.live && !s.polling,
        Action::Skip=>!s.live && s.entry==Entry::Queued,
    }
}

spec fn update(s:Child,a:Action)->Child {
    match a {
        Action::Wake=>Child{queued:true,requested:s.requested+1,
            entry:if s.queued {s.entry}else{Entry::Owed},..s},
        Action::Publish=>Child{entry:Entry::Queued,..s},
        Action::Begin=>Child{entry:Entry::Empty,queued:false,polling:true,covered:s.requested,..s},
        Action::Pending=>Child{polling:false,..s},
        Action::Finish|Action::Remove=>Child{polling:false,live:false,..s},
        Action::Skip=>Child{entry:Entry::Empty,..s},
    }
}

proof fn child_step(s:Child,a:Action)
    requires valid(s),allowed(s,a),
    ensures ({
        let t=update(s,a);
        &&& valid(t)
        &&& !s.live ==> !t.live && !t.polling && a!=Action::Begin
        &&& a==Action::Wake && s.polling ==> t.requested>t.covered && t.queued
        &&& a==Action::Pending && s.queued ==> t.queued && t.entry==s.entry
        &&& a!=Action::Begin ==> t.covered==s.covered
        &&& a==Action::Begin ==> t.covered==s.requested && !t.queued
    }),
{}

proof fn inserted()
    ensures valid(Child{live:true,polling:false,queued:true,entry:Entry::Queued,
        covered:0,requested:1}),
{}

spec fn next()->ActionPred<Child> {
    |s:Child,t:Child|s==t || exists|a:Action| allowed(s,a) && t==#[trigger] update(s,a)
}
spec fn done(goal:nat)->StatePred<Child> {
    |s:Child|!s.live || s.covered>=goal
}
spec fn rank(s:Child)->nat {
    if s.polling {3} else if s.entry==Entry::Owed {2} else {1}
}
spec fn service()->ActionPred<Child> {
    |s:Child,t:Child|valid(s) && s.live && s.queued && (
        if s.polling { t==update(s,Action::Pending) || t==update(s,Action::Finish) }
        else if s.entry==Entry::Owed { t==update(s,Action::Publish) }
        else {t==update(s,Action::Begin)})
}
spec fn within(goal:nat,n:nat)->StatePred<Child> {
    |s:Child| done(goal)(s) || (valid(s) && s.requested>=goal && rank(s)<=n)
}

proof fn repoll(model:TempPred<Child>,goal:nat)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(|s:Child|valid(s) && s.requested>=goal)
        .leads_to(lift_state(done(goal)))),
{
    let p=|n:nat|lift_state(within(goal,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within(goal,n);
        let b=within(goal,(n-1) as nat);
        assert forall|s:Child| #[trigger] a(s) && !b(s) implies enabled(service())(s) by {
            let action=if s.polling {Action::Pending} else if s.entry==Entry::Owed {
                Action::Publish
            } else {Action::Begin};
            assert(service()(s,update(s,action)));
        }
        let active=|s:Child|a(s) && !b(s);
        assert forall|s:Child,t:Child|active(s) && #[trigger] next()(s,t)
            implies (active(t) || b(t)) && (service()(s,t) ==> b(t)) by {
            if s!=t {
                let action=choose|a:Action|allowed(s,a) && t==#[trigger] update(s,a);
                child_step(s,action);
            }
        }
        wf1(model,next(),service(),active,b);
        entails_implies_leads_to(model,lift_state(b),lift_state(b));
        or_leads_to(model,lift_state(active),lift_state(b),lift_state(b));
        entails_implies_leads_to(model,p(n),lift_state(active).or(lift_state(b)));
        leads_to_trans(model,p(n),lift_state(active).or(lift_state(b)),lift_state(b));
    }
    leads_to_rank_step_one(model,p);
    let start=lift_state(|s:Child|valid(s) && s.requested>=goal);
    entails_implies_leads_to(model,start,p(3));
    leads_to_trans(model,start,p(3),p(0));
    entails_implies_leads_to(model,p(0),lift_state(done(goal)));
    leads_to_trans(model,start,p(0),lift_state(done(goal)));
}
}
fn main() {}

// Track one surviving clone. A different clone may claim the poll first.
// A callback detached from the wait map counts as scheduled until the
// task registers again. Registration precedes inspecting the core.
verus! {
struct Relay {
    polling:bool,
    done:bool,
    notified:bool,
    requested:nat,
    covered:nat,
    registered:bool,
    scheduled:bool,
    checking:bool,
    drain:bool,
    recheck:bool,
}
enum Turn {
    Wake, Drain, Register, CheckBusy, CheckIdle, Claim, PeerClaim,
    Pending, Finish, Review,
}
spec fn relay_ok(s:Relay)->bool {
    &&& s.covered<=s.requested
    &&& s.notified==(s.covered<s.requested)
    &&& s.done ==> !s.polling
    &&& !s.done ==> s.registered || s.scheduled
    &&& !s.done && !s.polling && s.notified ==>
        s.checking || s.scheduled || s.drain || s.recheck
}

spec fn can(s:Relay,a:Turn)->bool {
    !s.done && match a {
        Turn::Wake=>true,
        Turn::Drain=>s.drain,
        Turn::Register=>!s.checking,
        Turn::CheckBusy=>s.checking && s.polling,
        Turn::CheckIdle=>s.checking && !s.polling && !s.notified,
        Turn::Claim=>s.checking && !s.polling && s.notified,
        Turn::PeerClaim=>!s.polling && s.notified,
        Turn::Pending|Turn::Finish=>s.polling,
        Turn::Review=>s.recheck,
    }
}
spec fn advance(s:Relay,a:Turn)->Relay {
    match a {
        Turn::Wake=>Relay{notified:true,requested:s.requested+1,drain:true,..s},
        Turn::Drain=>Relay{registered:false,scheduled:s.scheduled||s.registered,drain:false,..s},
        Turn::Register=>Relay{registered:true,scheduled:false,checking:true,..s},
        Turn::CheckBusy|Turn::CheckIdle=>Relay{checking:false,..s},
        Turn::Claim|Turn::PeerClaim=>Relay{
            checking:a==Turn::PeerClaim && s.checking,
            notified:false,polling:true,covered:s.requested,..s},
        Turn::Pending=>Relay{polling:false,recheck:!cfg!(skip_recheck_control),..s},
        Turn::Review=>Relay{recheck:false,drain:s.drain || s.notified,..s},
        Turn::Finish=>Relay{done:true,polling:false,..s},
    }
}

proof fn relay_initial()
    ensures relay_ok(Relay{polling:false,done:false,notified:true,requested:1,covered:0,
        registered:true,scheduled:false,checking:true,drain:false,recheck:false}),
{}
proof fn relay_step(s:Relay,a:Turn)
    requires relay_ok(s),can(s,a),
    ensures ({
        let t=advance(s,a);
        &&& relay_ok(t)
        &&& s.polling ==> a!=Turn::Claim && a!=Turn::PeerClaim
        &&& a==Turn::Wake && s.polling ==> t.covered<t.requested && t.notified
        &&& a==Turn::Pending && s.notified ==> t.notified && !t.polling
        &&& a==Turn::Claim || a==Turn::PeerClaim ==> !t.notified && t.covered==s.requested
    }),
{}
spec fn relay_next()->ActionPred<Relay> {
    |s:Relay,t:Relay|s==t || exists|a:Turn|can(s,a) && t==#[trigger] advance(s,a)
}
spec fn relay_rank(s:Relay)->nat {
    if s.polling {5} else if s.checking {1} else if s.scheduled {2}
    else if s.drain {3} else {4}
}
spec fn service_turn(s:Relay)->Turn {
    if s.polling {Turn::Pending} else if s.checking {Turn::Claim}
    else if s.scheduled {Turn::Register} else if s.drain {Turn::Drain} else {Turn::Review}
}
spec fn relay_service()->ActionPred<Relay> {
    |s:Relay,t:Relay|relay_ok(s) && !s.done && s.notified && (
        t==advance(s,service_turn(s)) || (s.polling && t==advance(s,Turn::Finish))
        || (!s.polling && t==advance(s,Turn::PeerClaim)))
}
spec fn received(goal:nat)->StatePred<Relay> {
    |s:Relay|s.done || s.covered>=goal
}

proof fn shared_repoll(model:TempPred<Relay>,goal:nat)
    requires model.entails(always(lift_action(relay_next()))),
        model.entails(weak_fairness(relay_service())),
    ensures model.entails(lift_state(|s:Relay|relay_ok(s) && s.requested>=goal)
        .leads_to(lift_state(received(goal)))),
{
    let within=|n:nat| |s:Relay| received(goal)(s)
        || (relay_ok(s) && s.requested>=goal && relay_rank(s)<=n);
    let p=|n:nat|lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let b=within((n-1) as nat);
        let active=|s:Relay|within(n)(s) && !b(s);
        assert forall|s:Relay| #[trigger] active(s) implies enabled(relay_service())(s) by {
            assert(can(s,service_turn(s)));
            assert(relay_service()(s,advance(s,service_turn(s))));
        }
        assert forall|s:Relay,t:Relay|active(s) && #[trigger] relay_next()(s,t)
            implies (active(t) || b(t)) && (relay_service()(s,t) ==> b(t)) by {
            if s!=t {
                let a=choose|a:Turn|can(s,a) && t==#[trigger] advance(s,a);
                relay_step(s,a);
            }
        }
        wf1(model,relay_next(),relay_service(),active,b);
        entails_implies_leads_to(model,lift_state(b),lift_state(b));
        or_leads_to(model,lift_state(active),lift_state(b),lift_state(b));
        entails_implies_leads_to(model,p(n),lift_state(active).or(lift_state(b)));
        leads_to_trans(model,p(n),lift_state(active).or(lift_state(b)),lift_state(b));
    }
    leads_to_rank_step_one(model,p);
    let start=lift_state(|s:Relay|relay_ok(s) && s.requested>=goal);
    entails_implies_leads_to(model,start,p(5));
    leads_to_trans(model,start,p(5),p(0));
    entails_implies_leads_to(model,p(0),lift_state(received(goal)));
    leads_to_trans(model,start,p(0),lift_state(received(goal)));
}
}
