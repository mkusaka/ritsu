// These labels name operations, independent of their success or
// effect on rank. The target does not cancel or unwind.
verus! {
enum Input {
    GateRelease,
    ForwardSelected,
    PollTicket,
    Probe,
    ReleaseSnapshot,
    Report,
    PollDrain,
    Other,
}
struct Frame { position:Writer, last:Input }

spec fn relevant(s:Writer,i:Input)->bool {
    match s {
        Writer::Gate(Wait::Queued(_))=>i==Input::GateRelease || i==Input::ForwardSelected,
        Writer::Gate(Wait::Selected)=>i==Input::PollTicket,
        Writer::Gate(Wait::Observed)=>i==Input::Probe,
        Writer::Readers(Wait::Queued(_))=>i==Input::ReleaseSnapshot || i==Input::Report,
        Writer::Readers(Wait::Selected)=>i==Input::PollDrain,
        Writer::Readers(Wait::Observed)=>true,
    }
}

spec fn event(s:Writer,t:Writer,i:Input)->bool {
    &&& writer_next()(s,t)
    &&& relevant(s,i) ==> writer_service()(s,t)
}

spec fn legal()->ActionPred<Frame> {
    |s:Frame,t:Frame|event(s.position,t.position,t.last)
}

spec fn active_input()->ActionPred<Frame> {
    |s:Frame,t:Frame|relevant(s.position,t.last)
}

spec fn near(n:nat)->StatePred<Frame> {
    |s:Frame|remaining(s.position)<=n
}

proof fn writer_from_inputs(model:TempPred<Frame>,rank:nat)
    requires model.entails(always(lift_action(legal()))),model.entails(weak_fairness(active_input())),
    ensures model.entails(lift_state(near(rank)).leads_to(lift_state(near(0)))),
        forall|s:Frame| #[trigger] near(0)(s)==(s.position==Writer::Readers(Wait::Observed)),
{
    assert forall|s:Frame,t:Frame| #[trigger] legal()(s,t) implies
        remaining(t.position)<=remaining(s.position)
        && (active_input()(s,t) && remaining(s.position)>0 ==> remaining(t.position)<remaining(s.position)) by {
        if writer_service()(s.position,t.position) {writer_descent(s.position,t.position);}
    }
    let p=|n:nat|lift_state(near(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        assert forall|s:Frame| #[trigger] near(n)(s) implies enabled(active_input())(s) by {
            let input=match s.position {
                Writer::Gate(Wait::Queued(_))=>Input::GateRelease,
                Writer::Gate(Wait::Selected)=>Input::PollTicket,
                Writer::Gate(Wait::Observed)=>Input::Probe,
                Writer::Readers(Wait::Queued(_))=>Input::Report,
                Writer::Readers(Wait::Selected)=>Input::PollDrain,
                Writer::Readers(Wait::Observed)=>Input::Other,
            };
            let pos=match s.position {
                Writer::Gate(Wait::Observed)=>Writer::Readers(Wait::Observed),
                Writer::Gate(w)=>Writer::Gate(serve(w)),
                Writer::Readers(w)=>Writer::Readers(serve(w)),
            };
            let t=Frame{position:pos,last:input};
            assert(active_input()(s,t) && legal()(s,t));
        }
        wf1(model,legal(),active_input(),near(n),near((n-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(rank).leads_to(p(0))));
}
}
