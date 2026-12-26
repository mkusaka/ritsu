// Terminal epoll failures only. The terminal bit precedes detachment.
// No guarantee is made about a successful operation ever becoming ready.
include!("service.rs");
include!("../../ritsu/proofs/readiness.rs");

mod callbacks {
    include!("../../ritsu/proofs/inline_event.rs");
    use crate::{Wait,handoff,retry_interest};
    verus! {
        // Default Linux listeners and overflow listeners share Event.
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
            let mut pending=Some(id);
            let result=retry_interest(&mut pending,Some(error));
            let removed=cancel_event(h,t,pending.unwrap());
            assert(removed==Some(None::<W>));
            assert(!members(*old(h),old(t)@).contains_key(id));
            assert(members(*h,t@) =~= members(*old(h),old(t)@));
            result
        }
    }

    mod direct {
        include!("../../ritsu/proofs/edge.rs");
        use super::{subscribe_event,refresh_event,detach_event,select_event,cancel_event,members,fresh,Tail};
        use crate::{Wait,handoff};
        verus! {
        // inline-readiness detaches the descriptor first, dispatches
        // overflow observers and only then dispatches the held callback.
        // One of the overflow registrations may withdraw before detach.
        fn mixed_delivery<T>(direct:T,first:T,second:T,drop_peer:bool)->(out:(T,T,T))
            ensures out==(direct,first,second),
        {
            let (x,Tracked(px))=PPtr::new(direct);
            let (y,Tracked(py))=PPtr::new(first);
            let (z,Tracked(pz))=PPtr::new(second);
            let mut slot=None;
            let mut high=0u64;
            let key=enroll(&mut high,&mut slot).unwrap();
            let _=exchange(&mut slot,key,x);
            let overflow=enroll(&mut high,&mut slot);
            assert(overflow.is_none());
            let mut head=None;
            let mut tail=Tail::<Option<PPtr<T>>>::new();
            let mut next=0u128;
            assert(fresh(members(head,tail@),next));
            let mut a=subscribe_event(&mut head,&mut tail,&mut next,None);
            let _=refresh_event(&mut head,&mut tail,&mut a,Some(y));
            let mut b=subscribe_event(&mut head,&mut tail,&mut next,None);
            let _=refresh_event(&mut head,&mut tail,&mut b,Some(z));
            let held=detach_edge(&mut slot,high).unwrap();
            let old=if drop_peer {cancel_event(&mut head,&mut tail,a)} else {None};
            let (mut h,mut t)=detach_event(&mut head,&mut tail);
            let peer=if drop_peer {old.unwrap().unwrap()} else {
                assert(members(h,t@).contains_key(a));
                let (k,w)=select_event(&mut h,&mut t).unwrap();
                assert(k==a);
                w.unwrap()
            };
            assert(members(h,t@).contains_key(b));
            let (other,live)=select_event(&mut h,&mut t).unwrap();
            assert(other==b);
            let first=peer.into_inner(Tracked(py));
            let second=live.unwrap().into_inner(Tracked(pz));
            (held.into_inner(Tracked(px)),first,second)
        }
        // Each overflow visit reduces the number ahead of the direct
        // observer. Empty overflow leaves precisely the held callback.
        fn visit_overflow<W>(h:&mut super::Head<W>,t:&mut Tail<W>)->(out:Option<(u128,W)>)
            requires vstd::std_specs::btree::btree_map_wf(old(t)),super::fifo(*old(h),old(t)@),
            ensures handoff()(Wait::Queued(members(*old(h),old(t)@).dom().len()),
                if out.is_some(){Wait::Queued(members(*final(h),final(t)@).dom().len())}else{Wait::Selected}),
        {
            let out=select_event(h,t);
            if let Some((id,_))=out {
                assert(members(*h,t@).dom() =~= members(*old(h),old(t)@).dom().remove(id));
            }
            out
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
