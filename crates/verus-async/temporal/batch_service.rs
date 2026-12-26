// Shared callback service for an ordered queue or two chained queues.
verus! {
struct Dispatch {
    reads:nat,
    writes:nat,
    calling:bool,
    failed:bool,
    guarded:bool,
}
spec fn work(s:Dispatch)->nat {
    2*(s.reads+s.writes)+if s.calling {1nat} else {0nat}
}
spec fn advance_dispatch(s:Dispatch,panic:bool,call:bool)->Dispatch {
    if s.calling {
        Dispatch{calling:false,failed:s.failed || (panic && !s.guarded),..s}
    } else if s.reads>0 {
        Dispatch{reads:(s.reads-1) as nat,calling:call,..s}
    } else if s.writes>0 {
        Dispatch{writes:(s.writes-1) as nat,calling:call,..s}
    } else {s}
}

fn callback_return<F>(saved:&mut Option<F>,fault:Option<F>,guarded:bool,Ghost(s):Ghost<Dispatch>)
    ->(discard:Option<F>)
    requires s.calling,s.failed==old(saved).is_some(),s.guarded==guarded,
    ensures advance_dispatch(s,fault.is_some(),false)==(Dispatch{calling:false,failed:final(saved).is_some(),..s}),
        if guarded || old(saved).is_some() {
            *final(saved)==*old(saved) && discard==fault
        } else {
            *final(saved)==fault && discard.is_none()
        },
{
    match fault {
        Some(f)=>retain_failure(saved,f,guarded),
        None=>None,
    }
}

}

// A scheduled turn either visits one slot or returns from the in-flight
// callback. Its outcome is unconstrained. A failed callback does not
// need to succeed on any later attempt.
verus! {
struct DispatchTurn { state:Dispatch,scheduled:bool,panic:bool,call:bool }
spec fn scheduled_turn()->ActionPred<DispatchTurn> {
    |s:DispatchTurn,t:DispatchTurn|t.scheduled
}
spec fn turn_rule()->ActionPred<DispatchTurn> {
    |s:DispatchTurn,t:DispatchTurn|t.state==if t.scheduled {
        advance_dispatch(s.state,t.panic,t.call)
    } else {s.state}
}
spec fn remaining_turns(n:nat)->StatePred<DispatchTurn> {
    |s:DispatchTurn|work(s.state)<=n
}

proof fn detached_drains(model:TempPred<DispatchTurn>,n:nat)
    requires model.entails(always(lift_action(turn_rule()))),
        model.entails(weak_fairness(scheduled_turn())),
    ensures model.entails(lift_state(remaining_turns(n)).leads_to(lift_state(remaining_turns(0)))),
{
    assert forall|s:DispatchTurn,t:DispatchTurn| #[trigger] turn_rule()(s,t) implies
        work(t.state)<=work(s.state)
        && (scheduled_turn()(s,t) && work(s.state)>0 ==> work(t.state)<work(s.state)) by {
        if s.state.calling {} else if s.state.reads>0 {} else if s.state.writes>0 {}
    }
    let p=|k:nat|lift_state(remaining_turns(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        assert forall|s:DispatchTurn| #[trigger] remaining_turns(k)(s) implies enabled(scheduled_turn())(s) by {
            let t=DispatchTurn{state:advance_dispatch(s.state,false,false),scheduled:true,panic:false,call:false};
            assert(scheduled_turn()(s,t) && turn_rule()(s,t));
        }
        wf1(model,turn_rule(),scheduled_turn(),remaining_turns(k),remaining_turns((k-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(n).leads_to(p(0))));
}
}
