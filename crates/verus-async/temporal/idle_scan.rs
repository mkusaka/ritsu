// Scan recurrence on an open worker with physical room. A peer scan
// denotes calling steal. The victim need not have any jobs or free seats.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/idle.rs");
verus! {
#[derive(Clone, Copy)]
struct Loop {
    turn:u8,
    armed:bool,
    warm:bool,
    draining:bool,
    scans:nat,
}
spec fn priority(s:Loop)->bool {
    !s.armed && s.turn==1 && s.draining && s.warm
}
spec fn advance(s:Loop,t:Loop)->bool {
    &&& t.turn==(if s.turn==31 {0int} else {s.turn+1})
    &&& t.warm==(s.warm || t.turn==0)
    &&& !t.armed
}
spec fn full(s:Loop)->bool { s.armed || s.turn==0 }

// The post-scan state may include a spurious park return. Before a
// scan, either a tick succeeds or an idle worker registers and retries.
// On a full pass that skipped a peer, local admission must have won.
spec fn pass(peer:bool)->ActionPred<Loop> {
    |s:Loop,t:Loop| {
        &&& t.turn<32
        &&& (t.scans==s.scans+1 || {
            &&& t.scans==s.scans
            &&& (if peer {!priority(s) || cfg!(skip_priority_control)} else {!full(s)})
            &&& (if full(s) {
                advance(s,t) && t.draining
            } else {
                advance(s,t) || (t.armed && s.turn==t.turn && s.warm==t.warm)
            })
        })
    }
}

// Retrying an availability check can clear draining on a local miss.
// It cannot invalidate a priority scan without first trying a peer.
spec fn run(peer:bool)->ActionPred<Loop> {
    |s:Loop,t:Loop| pass(peer)(s,t) || s==t ||
        (!s.armed && !full(s) && !priority(s) && t==Loop{draining:false,..s})
}

spec fn rank(peer:bool,s:Loop)->nat {
    let turns=if s.turn!=0 {34-s.turn} else if s.warm {2int} else {34int};
    if (peer && priority(s)) || (!peer && full(s)) {1nat}
    else {(2*turns+(if s.armed {0int} else {1int})) as nat}
}

proof fn descent(peer:bool,s:Loop,t:Loop)
    requires s.turn<32,run(peer)(s,t),s.scans==t.scans,
    ensures rank(peer,t)<=rank(peer,s),pass(peer)(s,t) ==> rank(peer,t)<rank(peer,s),
{}

spec fn within(peer:bool,k:nat,n:nat)->StatePred<Loop> {
    |s:Loop|s.turn<32 && (s.scans>k || (s.scans==k && rank(peer,s)<=n))
}

proof fn recurrence(model:TempPred<Loop>,peer:bool,k:nat)
    requires model.entails(always(lift_action(run(peer)))),
        model.entails(weak_fairness(pass(peer))),
    ensures model.entails(lift_state(within(peer,k,69)).leads_to(lift_state(within(peer,k,0)))),
        forall|s:Loop| #[trigger] within(peer,k,69)(s)==(s.turn<32 && s.scans>=k),
        forall|s:Loop| #[trigger] within(peer,k,0)(s)==(s.turn<32 && s.scans>k),
{
    let p=|n:nat|lift_state(within(peer,k,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within(peer,k,n);
        let b=within(peer,k,(n-1) as nat);
        let action=pass(peer);
        let step=run(peer);
        assert forall|s:Loop| #[trigger] a(s) implies enabled(action)(s) by {
            assert(action(s,Loop{scans:s.scans+1,..s}));
        }
        assert forall|s:Loop,t:Loop|a(s) && #[trigger] step(s,t)
            implies a(t) && (action(s,t) ==> b(t)) by {
            if s.scans==t.scans {descent(peer,s,t);}
        }
        wf1(model,step,action,a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(69).leads_to(p(0))));
}
}

verus! {
spec fn project(out:(u8,bool,bool,bool,bool,bool,bool),k:nat)->Loop {
    Loop{turn:out.0,armed:out.1,warm:out.2,draining:out.3,scans:if out.4 {k+1} else {k}}
}

// Replay a non-closing drive iteration with multiple workers. An
// admitted job is assumed to leave a consumable ticket. Parking folds
// in the eventual return (which can be spurious). Capacity refreshes
// without a scan may stutter and are not fair-pass witnesses.
fn drive_iteration(turn:u8,armed:bool,warm:bool,draining:bool,hinted:bool,
    preempt:bool,local:bool,fallback:bool,tick:bool,before:bool,after:bool,
    peer:bool,Ghost(k):Ghost<nat>)->(out:(u8,bool,bool,bool,bool,bool,bool))
    requires turn<32,(preempt||local||fallback) ==> tick,
    ensures ({
        let s=Loop{turn,armed,warm,draining,scans:k};
        let t=project(out,k);
        &&& run(peer)(s,t)
        &&& (!out.5 || out.4) ==> pass(peer)(s,t)
        &&& out.6 ==> out.4
    }),
{
    let full=scan_peers(armed,turn);
    let preferred=prefer_peer(armed,turn,draining,warm);
    let stolen=preferred && preempt;
    let visited=!stolen && scan_local(full,draining,hinted);
    let busy=if visited {local} else {draining};
    let accepted=visited && local;
    let retry=!stolen && !accepted && full;
    let hit=stolen || accepted || (retry && fallback);
    let counted=if peer {preferred || retry} else {visited};
    if armed && !hit {return (0,false,false,busy,counted,false,true);}
    if tick {
        let next=next_turn(turn);
        return (next,false,warm || next==0,busy,counted,false,false);
    }
    let refresh=refresh_capacity(before,!before && after);
    (turn,!refresh,warm,busy,counted,refresh,false)
}
}
