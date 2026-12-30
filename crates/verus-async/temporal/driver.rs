// Finite detached Event batches, not the native socket driver.
include!("service.rs");
fn main() {}

mod callbacks {
    include!("../../ritsu/proofs/inline_event.rs");
    use crate::{Wait,handoff};
    verus! {
        // After terminal detach, re-polling skips the callback queue.
        fn terminal_poll<W>(head:&mut Head<W>,q:&mut Tail<W>,ticket:u128,waker:W)
            ->(out:((Head<W>,Tail<W>),W))
            requires btree_map_wf(old(q)),fifo(*old(head),old(q)@),ticket<u128::MAX,
                members(*old(head),old(q)@).contains_key(ticket),
            ensures members(out.0.0,out.0.1@)==members(*old(head),old(q)@),
                out.1==waker,members(*final(head),final(q)@).is_empty(),
        {
            let batch=detach_event(head,q);
            let mut id=ticket;
            match refresh_event(head,q,&mut id,waker) {
                Err(w)=>{let active=listening(id);assert(!active);(batch,w)},
                Ok(w)=>{assert(false);(batch,w)},
            }
        }

        // Once detached, the ordered iterator visits the inline head
        // first and then every key in the overflow tree. An unarmed
        // registration is still one finite traversal step.
        spec fn rank<W>(m:Map<u128,W>,target:u128)->Wait {
            Wait::Queued(m.dom().filter(|k:u128|k<target).len())
        }
        fn visit<W>(h:&mut Head<Option<W>>,t:&mut Tail<Option<W>>,target:u128)->(out:(u128,Option<W>))
            requires btree_map_wf(old(t)),fifo(*old(h),old(t)@),
                members(*old(h),old(t)@).contains_key(target),members(*old(h),old(t)@)[target].is_some(),
            ensures handoff()(rank(members(*old(h),old(t)@),target),
                    if out.0==target {Wait::Selected}else{rank(members(*final(h),final(t)@),target)}),
                out.0==target ==> out.1==members(*old(h),old(t)@)[target],
                out.0!=target ==> members(*final(h),final(t)@).contains_key(target)
                    && members(*final(h),final(t)@)[target]==members(*old(h),old(t)@)[target],
        {
            let (key,waker)=select_event(h,t).unwrap();
            proof {
                let a=members(*old(h),old(t)@).dom().filter(|k:u128|k<target);
                let b=members(*h,t@).dom().filter(|k:u128|k<target);
                if key==target {
                    assert(a =~= Set::<u128>::empty()) by {
                        assert forall|j:u128| #[trigger] a.contains(j) implies false by {
                            assert(members(*old(h),old(t)@).contains_key(j));
                        }
                    }
                } else {
                    assert(a.contains(key));
                    assert(b =~= a.remove(key));
                }
            }
            (key,waker)
        }

        // Terminal failure is sticky. A listener created after the
        // broadcast is removed by the recheck rather than left asleep.
        fn late_failure<W,E>(h:&mut Head<Option<W>>,t:&mut Tail<Option<W>>,counter:&mut u128,error:E)
            ->(out:Result<Option<u128>,E>)
            requires btree_map_wf(old(t)),fifo(*old(h),old(t)@),
                fresh(members(*old(h),old(t)@),*old(counter)),*old(counter)<u128::MAX,
            ensures out==Err::<Option<u128>,E>(error),
                members(*final(h),final(t)@)==members(*old(h),old(t)@),
        {
            let id=subscribe_event(h,t,counter,None);
            let removed=cancel_event(h,t,id);
            assert(removed==Some(None::<W>));
            assert(!members(*old(h),old(t)@).contains_key(id));
            assert(members(*h,t@) =~= members(*old(h),old(t)@));
            Err(error)
        }
    }
}

verus! {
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
