// A submitted job retains its FIFO position when its observer disappears.
// Selected is dispatch and Observed is terminal disposition of the reply.
include!("service.rs");
include!("../../ritsu/proofs/blocking.rs");
mod elastic { include!("../../ritsu/proofs/elastic.rs"); }

verus! {
fn project_dispatch<S>(q:&mut VecDeque<S>,closed:bool,Ghost(rank):Ghost<nat>) -> (sender:S)
    requires rank<old(q)@.len(),
    ensures sender==old(q)@[0],
        rank>0 ==> final(q)@[rank-1]==old(q)@[rank as int],
        handoff()(Wait::Queued(rank),if rank==0 { Wait::Selected }
            else { Wait::Queued((rank-1) as nat) }),
{
    jobs::dispatch(q,closed)
}

fn project_elastic_dispatch<J,P>(q:&mut VecDeque<(J,P)>,threads:usize,idle:usize,
    limit:usize,Ghost(rank):Ghost<nat>)
    ->(entry:(J,P))
    requires rank<old(q)@.len(),0<idle<=threads,limit>0,
    ensures entry==old(q)@[0],
        rank>0 ==> final(q)@[rank-1]==old(q)@[rank as int],
        handoff()(Wait::Queued(rank),if rank==0 {Wait::Selected}
            else {Wait::Queued((rank-1) as nat)}),
{
    elastic::serve(q,threads,idle,limit).2.unwrap()
}

fn project_reply<T,E>(pending:bool,result:Result<T,E>)->(out:(Slot<T>,Option<T>,Option<E>))
    ensures observe()(Wait::Selected,
        if out.0 is Empty { Wait::Selected } else { Wait::Observed }),
        out.0 is Full <==> pending && result.is_ok(),
        out.1.is_some() <==> !pending && result.is_ok(),
        out.2.is_some() <==> result.is_err(),
{
    let mut queue=VecDeque::new();
    queue.push_back(if pending {Slot::Empty} else {Slot::Closed});
    complete(&mut queue,true,result)
}

proof fn accepted_job(model:TempPred<Wait>,predecessors:nat)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),
        model.entails(weak_fairness(observe())),
    ensures model.entails(lift_state(queued(predecessors)).leads_to(lift_state(consumed()))),
{
    eventual_observation(model,predecessors);
}
}
