// A capacity-one actor receives an accepted request after sealing.
// The reply callback withdraws the receiver itself. Only its nested
// discard can fail in this cut, and callback completion is independent
// of the lifetime of the receiver endpoint.
#[path = "../../ritsu/src/channel_steps.rs"]
mod actor_queue;
#[path = "../../ritsu/src/channel/actor_steps.rs"]
mod actor_steps;
#[path = "../../ritsu/src/channel/wait_input.rs"]
mod actor_input;

verus! {
fn withdraw_actor_reply<M,T,W,F,R:Fn(T)->Outcome<F>,D:Fn(F)>(
    message:M,answer:T,wake:W,run:R,dispose:D)
    ->(out:(M,W,Option<F>,Ghost<Outcome<F>>))
    requires forall|item:T| #[trigger] run.requires((item,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures out.0==message,out.1==wake,
        run.ensures((answer,),out.3@),
        match out.3@ {
            Some((f,true))=>out.2.is_none() && dispose.ensures((f,),()),
            Some((f,false))=>out.2==Some(f),
            None=>out.2.is_none(),
        },
{
    let (request,Tracked(request_owner))=PPtr::new(message);
    let mut input=actor_input::SendInput(Some(request));
    let (mut s,tx,rx)=Session::<PPtr<T>,W>::channel();
    let mut queue=std::collections::VecDeque::new();
    let admission=match actor_queue::commit(&mut queue,false,1,(input.take(),Some(tx))) {
        Ok(())=>Ok(()),
        Err(actor_queue::TrySendError::Closed(entry))=>Err(entry),
        Err(actor_queue::TrySendError::Full(entry))=>Err(entry),
    };
    assert(input.0.is_none() && admission.is_ok());
    let receiver=match actor_steps::admitted(admission,rx) {
        Ok(receipt)=>receipt,
        Err(_)=>unreachable!(),
    };
    let (_,empty,_,Tracked(live))=s.poll(receiver,wake);
    assert(empty.is_none() && live.is_some());

    let mut closed=false;
    let _=actor_queue::seal(&mut closed);
    let (payload,reply)=actor_queue::consume(&mut queue,closed).unwrap();
    assert(closed && queue@.len()==0 && payload==request);
    let (ptr,own)=PPtr::new(answer);
    let (rejected,observer,Tracked(right))=s.publish_or_abandon(reply.unwrap(),Some(ptr));
    assert(rejected.is_none());
    let tracked callback=right.tracked_unwrap();
    let (error,trace)=discard_reply(&mut s,Tracked(live.tracked_unwrap()),own,run,dispose);
    assert(s.pending());
    s.finish(Tracked(callback),error.is_none());
    proof { s.settled(); }
    assert(s.log@.commits==1 && s.log@.discards==1 && s.log@.takes==0);
    assert(s.edge@.in_flight==error.is_some());
    (payload.into_inner(Tracked(request_owner)),observer.unwrap(),error,trace)
}
}
