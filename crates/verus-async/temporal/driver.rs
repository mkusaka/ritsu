// Terminal epoll failures only. The terminal bit precedes detachment.
// No guarantee is made about a successful operation ever becoming ready.
include!("service.rs");
include!("../../ritsu/proofs/readiness.rs");

mod callbacks {
    include!("../../ritsu/proofs/listener.rs");
    verus! {
        // If the task polls after the failure broadcast has taken its
        // batch, the old ticket is ready even before the callback runs.
        pub fn terminal_poll<W>(q:&mut BTreeMap<u128,W>,ticket:u128,waker:W)
            ->(out:(BTreeMap<u128,W>,W))
            requires btree_map_wf(old(q)),ticket<u128::MAX,old(q)@.contains_key(ticket),
            ensures out.0@==old(q)@,out.1==waker,final(q)@.is_empty(),
        {
            let batch=detach(q);
            let mut id=ticket;
            match poll_listener(q,&mut id,waker) {
                Err(w)=>{let active=listening(id);assert(!active);(batch,w)},
                Ok(w)=>{assert(false);(batch,w)},
            }
        }
    }
}

verus! {
fn retry_after_failure<T,E>(listener:&mut Option<T>,failure:E,interrupted:bool)
    ->(out:Result<(),E>)
    ensures *final(listener)==*old(listener),out==Err::<(),E>(failure),
        observe()(Wait::Selected,if out.is_err(){Wait::Observed}else{Wait::Selected}),
{
    if interrupted {retry_interrupted(Some(failure))}
    else {
        match retry_interest(listener,Some(failure)) {
            Err(e)=>Err(e),Ok(_)=>Ok(()),
        }
    }
}

// The tracked callback is in a finite detached batch. Each earlier
// callback returns or unwinds, then an effective wake schedules repoll.
proof fn eventual_failure(model:TempPred<Wait>,earlier:nat)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),
        model.entails(weak_fairness(observe())),
    ensures model.entails(lift_state(queued(earlier)).leads_to(lift_state(consumed()))),
{
    eventual_observation(model,earlier);
}
}
