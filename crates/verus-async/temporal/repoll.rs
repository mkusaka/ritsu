// Each requested turn is serviced even if no finite bound on the
// number of Pending returns is available. A later Pending creates a
// fresh turn. The proof never needs fairness of join observation.
include!("runnable.rs");
verus! {
struct Round {
    turn:nat,
    phase:Abort,
}
spec fn recurrent_post()->ActionPred<Round> {
    |s:Round,t:Round| s.turn==t.turn && posting()(s.phase,t.phase)
}
spec fn again(s:Round,t:Round)->bool {
    &&& s.phase==Abort::Claimed
    &&& t.turn==s.turn+if cfg!(repeat_turn_control){0nat}else{1nat}
    &&& legal(t.phase) && rank(t.phase)>3
}
spec fn recurrent_owner()->ActionPred<Round> {
    |s:Round,t:Round| again(s,t) || (s.turn==t.turn && owner_service()(s.phase,t.phase))
}
spec fn recurrent_step()->ActionPred<Round> {
    |s:Round,t:Round| recurrent_post()(s,t) || recurrent_owner()(s,t)
        || (s.turn==t.turn && next()(s.phase,t.phase))
}
spec fn by_turn(turn:nat,n:nat)->StatePred<Round> {
    |s:Round|legal(s.phase) && (s.turn>turn || (s.turn==turn && rank(s.phase)<=3+n))
}
spec fn round_action(n:nat)->ActionPred<Round> {
    if n>=8 {recurrent_post()} else {recurrent_owner()}
}
proof fn service_step(s:Round,t:Round,turn:nat,n:nat)
    requires n>0,by_turn(turn,n)(s),recurrent_step()(s,t),
    ensures by_turn(turn,n)(t), round_action(n)(s,t) ==> by_turn(turn,(n-1) as nat)(t),
{
    if !again(s,t) && s.turn==turn {
        decrease(s.phase,t.phase,n+3);
    }
}
proof fn service_enabled(s:Round,n:nat)
    requires legal(s.phase),
    ensures enabled(round_action(n))(s),
{
    let p=if n>=8 {
        match s.phase {
            Abort::Captured=>Abort::Owed,
            Abort::Owed=>Abort::Published(0),
            _=>s.phase,
        }
    } else {
        match s.phase {
            Abort::Published(i)=>if i==0 {Abort::Claimed} else {Abort::Published((i-1) as nat)},
            Abort::Claimed=>Abort::Cleaning,
            Abort::Cleaning=>Abort::Resolved,
            _=>s.phase,
        }
    };
    assert(round_action(n)(s,Round{phase:p,..s}));
}

proof fn each_turn(model:TempPred<Round>,turn:nat)
    requires model.entails(always(lift_action(recurrent_step()))),
        model.entails(weak_fairness(recurrent_post())),
        model.entails(weak_fairness(recurrent_owner())),
    ensures model.entails(lift_state(by_turn(turn,9)).leads_to(lift_state(by_turn(turn,0)))),
        forall|s:Round| #[trigger] by_turn(turn,9)(s)==(legal(s.phase) && s.turn>=turn),
        forall|s:Round| s.turn==turn ==> #[trigger] by_turn(turn,0)(s)==
            (s.phase==Abort::Claimed || s.phase==Abort::Cleaning ||
             s.phase==Abort::Resolved || s.phase==Abort::Taken),
{
    let p=|n:nat|lift_state(by_turn(turn,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=by_turn(turn,n);
        let b=by_turn(turn,(n-1) as nat);
        let action=round_action(n);
        assert forall|s:Round| #[trigger] a(s) implies enabled(action)(s) by {
            service_enabled(s,n);
        }
        assert forall|s:Round,t:Round|a(s) && #[trigger] recurrent_step()(s,t)
            implies a(t) && (action(s,t) ==> b(t)) by {service_step(s,t,turn,n);}
        wf1(model,recurrent_step(),action,a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(9).leads_to(p(0))));
}

// The very same packet checks, credit retention and cleanup actions
// used for finite completion also witness the recurring service model.
proof fn lift_step(s:Task,t:Task,turn:nat)
    requires step_task()(s,t),
    ensures recurrent_step()(Round{turn,phase:s.phase},
        Round{turn:if repoll(s,t) {turn+1} else {turn},phase:t.phase}),
        task_owner()(s,t) ==> recurrent_owner()(Round{turn,phase:s.phase},
            Round{turn:if repoll(s,t) {turn+1} else {turn},phase:t.phase}),
        task_post()(s,t) ==> recurrent_post()(Round{turn,phase:s.phase},Round{turn,phase:t.phase}),
{}
}
