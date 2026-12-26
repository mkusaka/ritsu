// Reaper projection for a consumed entry after disconnection. This
// imports the executable tag, marker and permission-transfer witnesses.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/drain_batch.rs");

verus! {
enum RecoveryPhase { Scanning(nat), Missing, Visible(nat), Released }

// Scanning(n) has n+1 opportunities left before the single backup.
// Missing also represents leaving this policy early for a terminal
// observation. The observation then projects to arrival.
spec fn scan()->ActionPred<RecoveryPhase> {
    |s:RecoveryPhase,t:RecoveryPhase| match s {
        RecoveryPhase::Scanning(n)=> t==RecoveryPhase::Missing ||
            (n>0 && t==RecoveryPhase::Scanning((n-1) as nat)),
        _=>false,
    }
}
spec fn scanning(n:nat)->StatePred<RecoveryPhase>{
    |s:RecoveryPhase|s==RecoveryPhase::Scanning(n)
}
spec fn beyond_scan()->StatePred<RecoveryPhase>{
    |s:RecoveryPhase|s==RecoveryPhase::Missing
}


spec fn arrival()->ActionPred<RecoveryPhase>{
    |s:RecoveryPhase,t:RecoveryPhase| s==RecoveryPhase::Missing && t is Visible
}
spec fn consume_one()->ActionPred<RecoveryPhase> {
    |s:RecoveryPhase,t:RecoveryPhase| match s {
        RecoveryPhase::Visible(n)=> if n==0 { t==RecoveryPhase::Released }
            else { t==RecoveryPhase::Visible((n-1) as nat) },
        _=>false,
    }
}
spec fn reap_next()->ActionPred<RecoveryPhase>{
    |s:RecoveryPhase,t:RecoveryPhase| s==t || scan()(s,t) || arrival()(s,t) || consume_one()(s,t)
}
spec fn visible(n:nat)->StatePred<RecoveryPhase>{
    |s:RecoveryPhase| s==RecoveryPhase::Visible(n)
}
spec fn freed()->StatePred<RecoveryPhase>{
    |s:RecoveryPhase| s==RecoveryPhase::Released
}

// Once a terminal CQE is visible behind a finite prefix, only local
// service is needed. Later CQEs cannot overtake the prefix.
proof fn reaper_progress(model:TempPred<RecoveryPhase>,ahead:nat)
    requires model.entails(always(lift_action(reap_next()))),
        model.entails(weak_fairness(consume_one())),
    ensures model.entails(lift_state(visible(ahead)).leads_to(lift_state(freed()))),
    decreases ahead,
{
    let p=visible(ahead);
    assert forall|s:RecoveryPhase| #[trigger] p(s) implies enabled(consume_one())(s) by {
        let t=if ahead==0 {RecoveryPhase::Released}
            else {RecoveryPhase::Visible((ahead-1) as nat)};
        assert(consume_one()(s,t));
    }
    if ahead==0 {
        wf1(model,reap_next(),consume_one(),p,freed());
    } else {
        let smaller=(ahead-1) as nat;
        let q=visible(smaller);
        wf1(model,reap_next(),consume_one(),p,q);
        reaper_progress(model,smaller);
        leads_to_trans(model,lift_state(p),lift_state(q),lift_state(freed()));
    }
}

// The kernel premise is separate. If no authorized terminal CQE ever
// arrives, Missing may stutter forever and the allocation must remain live.
proof fn after_disconnect(model:TempPred<RecoveryPhase>)
    requires model.entails(always(lift_action(reap_next()))),
        model.entails(weak_fairness(consume_one())),
        model.entails(weak_fairness(arrival())),
    ensures model.entails(lift_state(|s:RecoveryPhase|s==RecoveryPhase::Missing).leads_to(lift_state(freed()))),
{
    let pending=|s:RecoveryPhase|s==RecoveryPhase::Missing;
    let ready=|s:RecoveryPhase|s is Visible;
    assert forall|s:RecoveryPhase| #[trigger] pending(s) implies enabled(arrival())(s) by {
        assert(arrival()(s,RecoveryPhase::Visible(0)));
    }
    wf1(model,reap_next(),arrival(),pending,ready);
    let rank=|n:nat|lift_state(visible(n));
    let goal=lift_state(freed());
    assert forall|n:nat| #[trigger] model.entails(rank(n).leads_to(goal)) by {
        reaper_progress(model,n);
    }
    leads_to_exists_intro(model,rank,goal);
    assert forall|ex:Execution<RecoveryPhase>| #[trigger] lift_state(ready).satisfied_by(ex)
        implies tla_exists(rank).satisfied_by(ex) by {
        match ex.head() { RecoveryPhase::Visible(n)=>{assert(rank(n).satisfied_by(ex));}, _=>{} }
    }
    entails_implies_leads_to(model,lift_state(ready),tla_exists(rank));
    leads_to_trans(model,lift_state(ready),tla_exists(rank),goal);
    leads_to_trans(model,lift_state(pending),lift_state(ready),goal);
}

// Finite local service suffices to leave the countdown. It cannot
// substitute for a successful completion after either submission.
proof fn finite_scans(model:TempPred<RecoveryPhase>,n:nat)
    requires model.entails(always(lift_action(reap_next()))),
        model.entails(weak_fairness(scan())),
    ensures model.entails(lift_state(scanning(n)).leads_to(lift_state(beyond_scan()))),
    decreases n,
{
    let p=scanning(n);
    let done=beyond_scan();
    assert forall|s:RecoveryPhase| #[trigger] p(s) implies enabled(scan())(s) by {
        assert(scan()(s,RecoveryPhase::Missing));
    }
    if n==0 {
        wf1(model,reap_next(),scan(),p,done);
    } else {
        let smaller=(n-1) as nat;
        let q=scanning(smaller);
        let either=|s:RecoveryPhase|done(s)||q(s);
        wf1(model,reap_next(),scan(),p,either);
        finite_scans(model,smaller);
        entails_implies_leads_to(model,lift_state(done),lift_state(done));
        or_leads_to(model,lift_state(done),lift_state(q),lift_state(done));
        assert forall|ex:Execution<RecoveryPhase>| #[trigger] lift_state(either).satisfied_by(ex) implies lift_state(done).or(lift_state(q)).satisfied_by(ex) by {}
        entails_implies_leads_to(model,lift_state(either),lift_state(done).or(lift_state(q)));
        leads_to_trans(model,lift_state(either),lift_state(done).or(lift_state(q)),lift_state(done));
        leads_to_trans(model,lift_state(p),lift_state(either),lift_state(done));
    }
}

proof fn after_first_loss(model:TempPred<RecoveryPhase>)
    requires model.entails(always(lift_action(reap_next()))),
        model.entails(weak_fairness(scan())),
        model.entails(weak_fairness(consume_one())),
        model.entails(weak_fairness(arrival())),
    ensures model.entails(lift_state(scanning(4)).leads_to(lift_state(freed()))),
{
    finite_scans(model,4);
    after_disconnect(model);
    leads_to_trans(model,lift_state(scanning(4)),lift_state(beyond_scan()),lift_state(freed()));
}

fn no_terminal(scans:&mut u8)->(due:bool)
    requires *old(scans)>0,
    ensures scan()(RecoveryPhase::Scanning((*old(scans)-1) as nat),
        if due {RecoveryPhase::Missing}
        else {RecoveryPhase::Scanning((*final(scans)-1) as nat)}),
        due==(*final(scans)==0),*final(scans)+1==*old(scans),
{
    replacement_due(true,scans)
}

// A non-terminal entry ahead of a terminal one consumes one rank
// without consuming the allocation. Use the same two release decisions
// as the data and drain paths. The final marker represents the end of
// its CQ scan, after individual completions have been processed.
fn project_event<T>(slot:&mut Option<T>,id:u64,token:u64,rc:i32,pending:usize,armed:bool,Ghost(ahead):Ghost<nat>)
    ->(out:Option<T>)
    requires old(slot).is_some(), id<u64::MAX, armed ==> pending==0,
        (ahead==0) == matches_data_or_drain((token,rc),id,pending,armed),
    ensures
        out.is_some() <==> ahead==0,
        out.is_some() ==> out==*old(slot) && final(slot).is_none(),
        out.is_none() ==> *final(slot)==*old(slot),
        consume_one()(RecoveryPhase::Visible(ahead),if out.is_some() {RecoveryPhase::Released}
                       else {RecoveryPhase::Visible((ahead-1) as nat)}),
{
    if witnessed(armed,token,rc) {
        after_drain(slot,true)
    } else {
        claim_completion(slot,id,token)
    }
}
}

verus! {
// Project one live flight out of a batch with arbitrary holes. Other
// data completions can make progress without decreasing this slot's
// ownership. A drain is projected at the end of the observed CQ scan.
fn project_batch<T,F:Fn(Entry<T>)>(slots:&mut [Option<Entry<T>>],id:u64,
    token:u64,rc:i32,pending:usize,armed:bool,dispose:F,Ghost(ahead):Ghost<nat>)
    requires id<u64::MAX,id%256<old(slots).len(),
        old(slots)@[(id%256) as int].is_some(),
        old(slots)@[(id%256) as int].unwrap().token==id,
        armed ==> pending==0,
        (ahead==0) == matches_data_or_drain((token,rc),id,pending,armed),
        forall|x:Entry<T>| #[trigger] dispose.requires((x,)),
    ensures final(slots).len()==old(slots).len(),
        final(slots)@[(id%256) as int].is_none() <==> ahead==0,
        ahead>0 ==> final(slots)@[(id%256) as int]==old(slots)@[(id%256) as int],
        consume_one()(RecoveryPhase::Visible(ahead),
            if final(slots)@[(id%256) as int].is_none() {RecoveryPhase::Released}
            else {RecoveryPhase::Visible((ahead-1) as nat)}),
{
    if witnessed(armed,token,rc) {
        retire_prefix(slots,true,dispose);
    } else {
        let ghost project=|x:Entry<T>| x.token;
        let get=|x:&Entry<T>| ->(y:u64) ensures y==x.token, {x.token};
        let item=claim_batch(slots,token,get,Ghost(project));
        if let Some(done)=item { dispose(done); }
    }
}
}
