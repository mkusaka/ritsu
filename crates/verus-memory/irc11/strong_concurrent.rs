// After a locked debit, another active owner can retain without taking
// the mutex. The load can see any debit or retain in this suffix.
include!("strong_pulse.rs");
verus! {
fn concurrent_count<T>(p:*mut Allocation<T>,Tracked(pool):Tracked<&Pool<T>>,
    Tracked(anchor):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(old_count):Ghost<AtomicPointsTo<usize>>,Ghost(prior):Ghost<nat>)->(out:usize)
    requires linked(p,pool),owns(pool,anchor),old_count.loc()==pool.count.loc(),
        old_count.get_timestamp(old(vs)@).is_some(),prior<=old_count.get_timestamp(old(vs)@).unwrap(),
        bounded_suffix(pool,prior),
    ensures 2<=out<=3,final(vs)@.contains(old(vs)@),
{
    proof {
        anchor.agree(&pool.credit);
        pool.count.get_timestamp_loc(old_count,old(vs)@);
    }
    let (remaining,_,Ghost(ld))=owner_count!(wrap_owner(p),[verus_exec_expr!(Tracked(anchor))],
        [verus_exec_expr!(Tracked(vs)),verus_exec_expr!(Tracked(&pool.count))]);
    assert(pool.count.hist().contains_timestamp(ld.timestamp));
    assert(prior<=ld.timestamp<=pool.last);
    remaining
}
}

verus! {
// A different thread can clone its active share without waiting for
// the gate. Roll back either failed retain and retire both successful
// credits after the original caller has returned the gate.
fn during_release<T>(a:*mut Allocation<Slot<T>>,p:*mut Allocation<T>,lock:&AtomicUsize,
    Tracked(g):Tracked<&mut Gate<T>>,Tracked(roots):Tracked<Pool<Slot<T>>>,
    Tracked(root):Tracked<&Share<Slot<T>>>,Tracked(payload):Tracked<Pool<T>>,
    Tracked(peer):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Tracked(successor):Tracked<&Share<Slot<T>>>,Tracked(survivor):Tracked<&Share<T>>,
    Tracked(remote):Tracked<&mut ViewSeen>,rounds:usize,budgets:(usize,usize))->(out:(Tracked<Pool<Slot<T>>>,Tracked<Pool<T>>))
    requires linked(a,&roots),owns(&roots,root),owns(&roots,successor),ready(lock,old(g),&roots),
        anchor_link(&payload,&old(g).snapshot),old(g).snapshot.value().unwrap().0==p,
        owns(&payload,&peer),owns(&payload,survivor),payload.n==3,roots.n>=2,
    ensures linked(a,&out.0@),restored(&roots,&out.0@),ready(lock,final(g),&out.0@),
        peer_done(&payload,&out.1@,final(g)),*final(g).snapshot.value()==*old(g).snapshot.value(),
        final(vs)@.contains(old(vs)@),final(remote)@.contains(old(remote)@),
        published(final(g)).contains(published(old(g))),
{
    let Tracked(mut entry)=acquire::<T>(lock,Tracked(&mut *g),Tracked(&mut *vs)).unwrap();
    let ghost acquired=vs@;
    proof {root.agree(&roots.credit);}
    let slot=&ptr_ref(a as *const Allocation<Slot<T>>,Tracked(root.borrow())).value;
    let Tracked(mut live)=release(p,Tracked(payload),Tracked(peer),Tracked(&mut *vs),|_ignored:T| ()).unwrap_err();
    let ghost debited=vs@;
    let ghost prior=live.last;
    let ghost count=live.count;
    assert(bounded_suffix(&live,prior));
    let (Tracked(current),Tracked(mut live),extra)=pulse(a,p,Tracked(roots),Tracked(successor),
        Tracked(live),Tracked(survivor),Tracked(&mut *remote),Ghost(prior),rounds,budgets);
    let held=slot.borrow(Tracked(&entry)).as_ref().unwrap();
    let ghost checked;
    let removed=detach_then_unlock!(
        verus_exec_expr!(concurrent_count(p,Tracked(&live),Tracked(held.1.borrow()),Tracked(&mut *vs),Ghost(count),Ghost(prior))),
        verus_exec_expr!(slot.borrow_mut(Tracked(&mut entry))),
        verus_exec_expr!({
            proof {checked=vs@;}
            unlock::<T>(lock,Tracked(&mut *g),Tracked(entry),Tracked(&mut *vs));
        }),
        last=>verus_exec_expr!({
            assert(g.stored.is_some());
            last
        }));
    assert(removed.is_none());
    proof {
        ThreadView::contains_trans(checked,debited,acquired);
        handoff(g,old(vs)@,published(old(g)),acquired,checked,vs@);
    }
    let Some((anchor,active,pending))=extra else{return (Tracked(current),Tracked(live));};
    let ghost before=remote@;
    let ghost gate=published(g);
    let Tracked(after)=if pending {
        settle_peer(a,lock,Tracked(&mut *g),Tracked(&current),
            Tracked(anchor.borrow()),p,Tracked(live),active,Tracked(&mut *remote))
    } else {
        drop_peer(a,lock,Tracked(&mut *g),Tracked(&current),
            Tracked(anchor.borrow()),p,Tracked(live),active,Tracked(&mut *remote))
    };
    proof {
        ThreadView::contains_trans(remote@,before,old(remote)@);
        ThreadView::contains_trans(published(g),gate,published(old(g)));
        live=after;
    }
    let ghost last=remote@;
    let remainder=release(a,Tracked(current),anchor,Tracked(&mut *remote),|_ignored:Slot<T>| ()).unwrap_err();
    assert(remainder@.n==roots.n);
    proof {ThreadView::contains_trans(remote@,last,old(remote)@);}
    (remainder,Tracked(live))
}
}
