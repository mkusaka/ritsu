// Ownership for all executable prefixes without a supplied failure trace.
// Retry progress separately consumes the actual observations because
// the pinned wrapper passes expected to update_fail.

mod physical {
include!("strong_guard.rs");
verus! {
// Drop the fresh credit if present and consume the original after the
// outstanding loan ends. Abandonment requires no synthetic cleanup.
fn close_prefix<T>(value:T,budget:usize)->(out:T)
    requires size_of::<Allocation<T>>()>0,
    ensures out==value,
{
    let (p,Tracked(mut s),Tracked(root),Tracked(mut view))=create(value);
    proof {root.agree(&s.credit);}
    let loan=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(&root))]);
    let trial=clone_prefix(p,Tracked(&mut s),Tracked(&root),Tracked(&mut view),budget);
    if let Ok(Some(extra))=trial {
        let Tracked(after)=release(p,Tracked(s),extra,Tracked(&mut view),|_ignored:T| ()).unwrap_err();
        proof {s=after;}
    }
    assert(s.n==1);
    let still_live=use_ref(loan);
    assert(*still_live==value);
    release(p,Tracked(s),Tracked(root),Tracked(&mut view),|v:T|->(x:T) ensures x==v, {v}).unwrap()
}

// Replay the failed decisions in order, passing the final observed
// value into the actual checked retain on the same allocation.
fn resume<T>(p:*mut Allocation<T>,Tracked(pool):Tracked<&mut Pool<T>>,
    Tracked(root):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,
    mut previous:usize,observed:Vec<usize>,Ghost(trace):Ghost<Seq<super::retry::Attempt<usize>>>)
    ->(out:Option<Tracked<Share<T>>>)
    requires linked(p,old(pool)),owns(old(pool),root),trace.len()==observed.len(),
        super::retry::losses(trace,0,trace.len()-1),previous==trace[0].expected,
        forall|i:int| 0<=i<trace.len() ==> #[trigger] trace[i].order==observe_order() &&
            0<trace[i].expected<usize::MAX && trace[i].actual==observed@[i],
        trace.last().post==old(pool).count,old(vs)@.contains(trace.last().end),
    ensures linked(p,final(pool)),owns(final(pool),root),
        final(pool).free==old(pool).free,final(pool).credit.resource()==old(pool).credit.resource(),
        final(pool).seen==old(pool).seen,final(vs)@.contains(trace[0].start),
        match out {
            None=>final(pool).n==old(pool).n && final(pool).count==old(pool).count,
            Some(new)=>trace.last().actual==old(pool).n &&
                final(pool).n==old(pool).n+1 && owns(final(pool),&new@),
        },
{
    let mut i=0usize;
    while i<observed.len()
        invariant i<=observed.len(),trace.len()==observed.len(),
            super::retry::losses(trace,0,trace.len()-1),
            forall|j:int| 0<=j<trace.len() ==> #[trigger] trace[j].order==observe_order() &&
                0<trace[j].expected<usize::MAX && trace[j].actual==observed@[j],
            i<trace.len() ==> previous==trace[i as int].expected,
            i>0 ==> previous==trace[i-1].actual,
        decreases observed.len()-i,
    {
        previous=super::miss(previous,observed[i],Ghost(trace[i as int]));
        i+=1;
    }
    proof {
        super::retry::bounded(trace,0,trace.len()-1);
        let last=trace.last();
        let t=last.op.load_timestamp;
        assert(pool.count.hist().contains_timestamp(t));
        assert(pool.base<=t<=pool.last);
        assert(previous==pool.count.hist().get(t).unwrap().0);
        assert(previous>0);
        ThreadView::contains_trans(vs@,last.end,trace[0].start);
    }
    let result=retain(p,Tracked(pool),Tracked(root),Tracked(&mut *vs),previous);
    proof {ThreadView::contains_trans(vs@,old(vs)@,trace[0].start);}
    result
}

// The surviving original handle is the sole owner at the boundary.
// Consume any new credit first, then retire the original allocation.
fn finish_retry<T>(p:*mut Allocation<T>,Tracked(pool):Tracked<Pool<T>>,
    Tracked(root):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,
    previous:usize,observed:Vec<usize>,Ghost(trace):Ghost<Seq<super::retry::Attempt<usize>>>)
    ->(out:T)
    requires linked(p,&pool),owns(&pool,&root),pool.n==1,trace.len()==observed.len(),
        super::retry::losses(trace,0,trace.len()-1),previous==trace[0].expected,
        forall|i:int| 0<=i<trace.len() ==> #[trigger] trace[i].order==observe_order() &&
            0<trace[i].expected<usize::MAX && trace[i].actual==observed@[i],
        trace.last().post==pool.count,old(vs)@.contains(trace.last().end),
    ensures out==pool.credit.resource().value().value,final(vs)@.contains(trace[0].start),
        forall|v:ThreadView| #[trigger] pool.seen.contains(v) ==> final(vs)@.contains(v),
{
    let tracked mut live=pool;
    let fresh=resume(p,Tracked(&mut live),Tracked(&root),Tracked(&mut *vs),previous,observed,Ghost(trace));
    if let Some(extra)=fresh {
        let ghost cloned=vs@;
        let Tracked(after)=release(p,Tracked(live),extra,Tracked(&mut *vs),|_ignored:T| ()).unwrap_err();
        proof {
            ThreadView::contains_trans(vs@,cloned,trace[0].start);
            live=after;
        }
    }
    assert(live.n==1);
    assert(live.credit.resource()==pool.credit.resource());
    assert(pool.seen.subset_of(live.seen));
    let ghost ready=vs@;
    let result=release(p,Tracked(live),Tracked(root),Tracked(&mut *vs),|v:T|->(x:T) ensures x==v, {v});
    proof {ThreadView::contains_trans(vs@,ready,trace[0].start);}
    assert(result.is_ok());
    assert(result.unwrap()==pool.credit.resource().value().value);
    assert forall|v:ThreadView| #[trigger] pool.seen.contains(v) implies vs@.contains(v) by {assert(live.seen.contains(v));}
    result.unwrap()
}
spec fn outstanding_refresh(p:AtomicPointsTo<usize>,last:nat,v:ThreadView)->nat {
    if p.get_timestamp(v).is_some() && p.get_timestamp(v).unwrap()<last {1} else {0}
}

// Execute the finite failure-side observation loop on the real count,
// then feed its last word into one checked production clone attempt.
fn measured_retain<T>(p:*mut Allocation<T>,Tracked(pool):Tracked<&mut Pool<T>>,
    Tracked(root):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(Option<Tracked<Share<T>>>,Ghost<nat>))
    requires linked(p,old(pool)),owns(old(pool),root),
    ensures linked(p,final(pool)),owns(final(pool),root),
        out.1@<=old(pool).last-old(pool).base,final(vs)@.contains(old(vs)@),
        old(pool).count.get_timestamp(old(vs)@)==Some(old(pool).last) ==> out.1@==0,
        final(pool).free==old(pool).free,final(pool).credit.resource()==old(pool).credit.resource(),
        final(pool).seen==old(pool).seen,
        old(pool).count.get_timestamp(old(vs)@).is_some() ==>
            old(pool).count.get_timestamp(old(vs)@).unwrap()+out.1@<=old(pool).last,
        one_step_back(old(pool).count,old(pool).last,old(vs)@) ==>
            out.1@<=outstanding_refresh(old(pool).count,old(pool).last,old(vs)@),
        out.0.is_none() && old(pool).count.get_timestamp(old(vs)@).is_some() ==>
            final(pool).count.get_timestamp(final(vs)@).is_some() &&
            final(pool).count.get_timestamp(final(vs)@).unwrap()>=
                old(pool).count.get_timestamp(old(vs)@).unwrap()+out.1@,
        out.0.is_some() ==> final(pool).count.get_timestamp(final(vs)@).is_some()
            && final(pool).count.get_timestamp(final(vs)@).unwrap()>=final(pool).last,
        final(pool).last==old(pool).last+if out.0.is_some() {1nat} else {0nat},
        match out.0 {
            None=>final(pool).n==old(pool).n && final(pool).count==old(pool).count,
            Some(new)=>final(pool).n==old(pool).n+1 && owns(final(pool),&new@),
        },
{
    proof {
        root.agree(&pool.credit);
        assert(pool.count.hist().contains_timestamp(pool.last));
        assert(pool.count.hist().is_max_timestamp(pool.last));
    }
    let header=wrap_owner(p).allocation(Tracked(root));
    let (candidate,Ghost(first),Ghost(at),misses)=super::read_until_match(&header.owners,
        Tracked(&pool.count),Tracked(&mut *vs),Ghost(pool.last));
    proof {
        assert(pool.count.hist().contains_timestamp(at));
        assert(pool.base<=first<=at<=pool.last);
        assert(candidate>0);
    }
    let ghost loaded=vs@;
    let result=retain(p,Tracked(pool),Tracked(root),Tracked(&mut *vs),candidate);
    proof {
        ThreadView::contains_trans(vs@,loaded,old(vs)@);
        if result.is_none() {pool.count.get_timestamp_monotonic(vs@,loaded);}
    }
    (result,misses)
}
// Hold the original loan across both the retry reads and the discharge
// of any acquired peer. Only the final owner can consume the allocation.
fn retire_measured<T>(p:*mut Allocation<T>,Tracked(pool):Tracked<Pool<T>>,
    Tracked(root):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>)->(out:(T,Ghost<nat>))
    requires linked(p,&pool),owns(&pool,&root),pool.n==1,
    ensures out.0==pool.credit.resource().value().value,out.1@<=pool.last-pool.base,
        final(vs)@.contains(old(vs)@),
        one_step_back(pool.count,pool.last,old(vs)@) ==>
            out.1@<=outstanding_refresh(pool.count,pool.last,old(vs)@),
        forall|v:ThreadView| #[trigger] pool.seen.contains(v) ==> final(vs)@.contains(v),
{
    proof {root.agree(&pool.credit);}
    let loan=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(&root))]);
    let tracked mut active=pool;
    let (trial,misses)=measured_retain(p,Tracked(&mut active),Tracked(&root),Tracked(&mut *vs));
    if let Some(peer)=trial {
        let ghost before=vs@;
        let Tracked(remaining)=release(p,Tracked(active),peer,Tracked(&mut *vs),|_ignored:T| ()).unwrap_err();
        proof {
            ThreadView::contains_trans(vs@,before,old(vs)@);
            active=remaining;
        }
    }
    assert(active.n==1);
    let alive=use_ref(loan);
    assert(*alive==pool.credit.resource().value().value);
    assert(pool.seen.subset_of(active.seen));
    let ghost ready=vs@;
    let result=release(p,Tracked(active),Tracked(root),Tracked(&mut *vs),|v:T|->(x:T) ensures x==v, {v});
    proof {ThreadView::contains_trans(vs@,ready,old(vs)@);}
    assert forall|v:ThreadView| #[trigger] pool.seen.contains(v) implies vs@.contains(v) by {
        assert(active.seen.contains(v));
    }
    (result.unwrap(),misses)
}
// Model a mailbox protected by the existing acquire gate. The worker
// cannot access the payload credit before recovering its cell permit.
fn hand_over<T>(p:*mut Allocation<T>,copy:Tracked<Share<T>>,
    creator:Tracked<ViewSeen>,Tracked(peer):Tracked<ViewSeen>)
    ->(out:(Tracked<Share<T>>,Tracked<ViewSeen>,Tracked<ViewSeen>))
    ensures out.0==copy,out.1@@.contains(creator@@),
        out.2@@.contains(out.1@@),out.2@@.contains(peer@),
{
    let (slot,permit)=PCell::new(Some((p,copy)));
    let (lock,Tracked(mut state),published_view)=gate::<T>(permit,creator);
    let tracked mut worker=peer;
    let entry=acquire(&lock,Tracked(&mut state),Tracked(&mut worker)).unwrap();
    assert(worker@.contains(published_view@@));
    let (raw,received)=slot.into_inner(entry).unwrap();
    assert(raw==p);
    (received,published_view,Tracked(worker))
}

// The creator starts at the current timestamp. Only a peer that first
// acquired a share can release it and advance history between attempts.
fn measured_cycle<T>(value:T,worker_last:bool,Tracked(peer):Tracked<ViewSeen>)->(out:(T,bool,Tracked<ViewSeen>))
    requires size_of::<Allocation<T>>()>0,
    ensures out.0==value,out.1 ==> out.2@@.contains(peer@),
{
    let (p,Tracked(mut pool),Tracked(root),Tracked(mut creator))=create(value);
    let (trial,Ghost(first))=measured_retain(p,Tracked(&mut pool),Tracked(&root),Tracked(&mut creator));
    assert(first==0);
    let granted=trial.is_some();
    let ghost mut handoff=peer@;
    if let Some(sent)=trial {
        let (copy,Tracked(after),Tracked(mut worker))=hand_over(p,sent,Tracked(creator),Tracked(peer));
        proof {
            creator=after;
            handoff=worker@;
            copy.borrow().agree(&pool.credit);
        }
        let loan=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(copy.borrow()))]);
        assert(*loan==value);
        if worker_last {
            let ghost leaving=creator@;
            let Tracked(only)=release(p,Tracked(pool),Tracked(root),Tracked(&mut creator),|_ignored:T| ()).unwrap_err();
            assert(only.seen.contains(leaving));
            let survivor=use_ref(loan);
            assert(*survivor==value);
            let (result,_)=retire_measured(p,Tracked(only),copy,
                Tracked(&mut worker));
            assert(worker@.contains(leaving));
            proof {ThreadView::contains_trans(worker@,handoff,peer@);}
            return (result,true,Tracked(worker));
        }
        let Tracked(rest)=release(p,Tracked(pool),copy,Tracked(&mut worker),|_ignored:T| ()).unwrap_err();
        proof {pool=rest;}
    }
    assert(granted ==> pool.seen.contains(handoff));
    let (result,_)=retire_measured(p,Tracked(pool),Tracked(root),Tracked(&mut creator));
    proof {
        if granted {
            assert(creator@.contains(handoff));
            ThreadView::contains_trans(creator@,handoff,peer@);
        }
    }
    assert(granted ==> creator@.contains(peer@));
    (result,granted,Tracked(creator))
}

spec fn one_step_back(p:AtomicPointsTo<usize>,last:nat,view:ThreadView)->bool {
    p.get_timestamp(view).is_some() && p.get_timestamp(view).unwrap()+1>=last
}

#[verifier::spinoff_prover]
fn rotate_credit<T>(p:*mut Allocation<T>,Tracked(pool):Tracked<Pool<T>>,
    Tracked(current):Tracked<Share<T>>,Tracked(active):Tracked<ViewSeen>,Tracked(standby):Tracked<ViewSeen>)
    ->(out:(Tracked<Pool<T>>,Tracked<Share<T>>,Tracked<ViewSeen>,Tracked<ViewSeen>,bool,Ghost<ThreadView>,Ghost<nat>))
    requires linked(p,&pool),owns(&pool,&current),pool.n==1,
        one_step_back(pool.count,pool.last,active@),
    ensures linked(p,&out.0@),owns(&out.0@,&out.1@),out.0@.n==1,
        out.0@.free==pool.free,out.0@.credit.resource()==pool.credit.resource(),
        out.2@@.contains(active@),out.6@<=1,
        out.6@+outstanding_refresh(out.0@.count,out.0@.last,out.2@@)<=
            outstanding_refresh(pool.count,pool.last,active@)+if out.4 {1nat} else {0nat},
        one_step_back(out.0@.count,out.0@.last,out.2@@),
        out.0@.last==pool.last+if out.4 {2nat} else {0nat},
        if out.4 {
            out.2@@.contains(standby@) && out.3@@.contains(out.5@) &&
            out.5@.contains(active@) && out.0@.seen==pool.seen.insert(out.5@)
        } else {
            out.1@==current && out.0@.seen==pool.seen && out.3@==standby
        },
{
    let tracked mut state=pool;
    let tracked mut source=active;
    let (trial,misses)=measured_retain(p,Tracked(&mut state),Tracked(&current),Tracked(&mut source));
    let Some(offer)=trial else {
        proof {state.count.get_timestamp_monotonic(source@,active@);}
        return (Tracked(state),Tracked(current),Tracked(source),Tracked(standby),false,Ghost(active@),misses);
    };
    let ghost prepared=source@;
    let (received,Tracked(mut origin),recipient)=hand_over(p,offer,Tracked(source),Tracked(standby));
    let ghost departure=origin@;
    proof {
        ThreadView::contains_trans(departure,prepared,active@);
        ThreadView::contains_trans(recipient@@,departure,active@);
        received.borrow().agree(&state.credit);
    }
    let loan=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(received.borrow()))]);
    let Tracked(rest)=release(p,Tracked(state),Tracked(current),Tracked(&mut origin),|_ignored:T| ()).unwrap_err();
    proof {
        rest.count.get_timestamp_loc(state.count,prepared);
        rest.count.get_timestamp_monotonic(departure,prepared);
        rest.count.get_timestamp_monotonic(recipient@@,departure);
        assert(one_step_back(rest.count,rest.last,recipient@@));
    }
    let survivor=use_ref(loan);
    assert(*survivor==pool.credit.resource().value().value);
    (Tracked(rest),received,recipient,Tracked(origin),true,Ghost(departure),misses)
}

#[verifier::spinoff_prover]
fn rotate_many<T>(value:T,budget:usize,Tracked(peer):Tracked<ViewSeen>)
    ->(out:(T,Ghost<Seq<ThreadView>>,Tracked<ViewSeen>,Ghost<nat>))
    requires size_of::<Allocation<T>>()>0,
    ensures out.0==value,out.3@<=out.1@.len()<=budget,
        out.1@.len()>0 ==> out.2@@.contains(peer@),
        forall|j:int| 0<=j<out.1@.len() ==> out.2@@.contains(#[trigger] out.1@[j]),
{
    let (p,Tracked(mut pool),Tracked(mut credit),Tracked(mut active))=create(value);
    let tracked mut standby=peer;
    let ghost original=pool.credit.resource();
    let ghost free=pool.free;
    let ghost start=pool.last;
    let ghost mut departed=Seq::<ThreadView>::empty();
    let ghost mut refreshes=0nat;
    let mut i=0usize;
    while i<budget
        invariant one_step_back(pool.count,pool.last,active@),
            i<=budget,departed.len()<=i,pool.last==start+2*departed.len(),
            refreshes+outstanding_refresh(pool.count,pool.last,active@)<=departed.len(),
            linked(p,&pool),owns(&pool,&credit),pool.n==1,
            pool.credit.resource()==original,pool.free==free,original.value().value==value,
            departed.len()==0 ==> standby==peer,
            departed.len()>0 ==> active@.contains(peer@),
            forall|j:int| 0<=j<departed.len() ==> pool.seen.contains(#[trigger] departed[j]),
        decreases budget-i,
    {
        let ghost previous=active@;
        let ghost seen=pool.seen;
        let (Tracked(next),Tracked(held),Tracked(caller),Tracked(other),sent,Ghost(debit),Ghost(misses))=
            rotate_credit(p,Tracked(pool),Tracked(credit),Tracked(active),Tracked(standby));
        proof {
            assert(misses<=1);
            refreshes=refreshes+misses;
            if departed.len()>0 {
                ThreadView::contains_trans(caller@,previous,peer@);
            }
            let prior=departed;
            if sent {departed=departed.push(debit);}
            assert forall|j:int| 0<=j<departed.len() implies next.seen.contains(#[trigger] departed[j]) by {
                if j<prior.len() {
                    assert(prior[j]==departed[j]);
                    assert(seen.contains(prior[j]));
                } else {
                    assert(departed[j]==debit);
                }
            }
            pool=next;
            credit=held;
            active=caller;
            standby=other;
        }
        i+=1;
    }
    assert(pool.last==start+2*departed.len());
    assert(pool.last<=start+2*budget);
    let ghost previous=active@;
    let (result,Ghost(tail))=retire_measured(p,Tracked(pool),Tracked(credit),Tracked(&mut active));
    assert(refreshes+tail<=departed.len());
    proof {
        if departed.len()>0 {ThreadView::contains_trans(active@,previous,peer@);}
        assert forall|j:int| 0<=j<departed.len() implies active@.contains(#[trigger] departed[j]) by {
            assert(pool.seen.contains(departed[j]));
        }
    }
    (result,Ghost(departed),Tracked(active),Ghost(refreshes+tail))
}
}
}
include!("strong_retry.rs");
