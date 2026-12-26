// Last active release while holding the gate. The protected slot is
// already empty and unlocked when this operation returns the credit
// that will invoke the payload destructor.
include!("strong_locked.rs");
verus! {
fn clear<T>(owner:*mut Allocation<T>,a:*mut Allocation<Slot<T>>,lock:&AtomicUsize,
    Tracked(g):Tracked<&mut Gate<T>>,Tracked(roots):Tracked<&Pool<Slot<T>>>,
    Tracked(root):Tracked<&Share<Slot<T>>>,Tracked(payload):Tracked<Pool<T>>,
    Tracked(active):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(*mut Allocation<T>,Tracked<Pool<T>>,Tracked<Share<T>>))
    requires linked(a,roots),owns(roots,root),ready(lock,old(g),roots),
        anchor_link(&payload,&old(g).snapshot),owns(&payload,&active),payload.n==2,old(g).snapshot.value().unwrap().0==owner,
    ensures ready(lock,final(g),roots),final(g).snapshot.value().is_none(),
        published(final(g)).contains(published(old(g))),published(final(g)).contains(final(vs)@),
        final(vs)@.contains(old(vs)@),final(vs)@.contains(published(old(g))),
        linked(out.0,&out.1@),owns(&out.1@,&out.2@),out.1@.n==1,
        out.1@.credit.resource()==payload.credit.resource(),out.1@.free==payload.free,
        payload.seen.subset_of(out.1@.seen),
        forall|v:ThreadView| #[trigger] payload.seen.contains(v) ==> final(vs)@.contains(v),
{
    // The last active owner cannot win the unlocked debit, even when
    // snapshot() reads a larger count from a previous upgrade.
    let tracked mut live=payload;
    let candidate=try_shared_release(owner,Tracked(&mut live),Tracked(active),Tracked(&mut *vs));
    assert(candidate.is_err());
    let credit=candidate.unwrap_err();
    let ghost probed=vs@;
    let Tracked(mut entry)=acquire::<T>(lock,Tracked(&mut *g),Tracked(&mut *vs)).unwrap();
    let ghost acquired=vs@;
    proof {root.agree(&roots.credit);ThreadView::contains_trans(acquired,probed,old(vs)@);}
    let slot=&ptr_ref(a as *const Allocation<Slot<T>>,Tracked(root.borrow())).value;
    let held=slot.borrow(Tracked(&entry)).as_ref().unwrap();
    let Tracked(rest)=release(owner,Tracked(live),credit,Tracked(&mut *vs),
        |_ignored:T| ()).unwrap_err();
    let ghost debited=vs@;
    let ghost observed;
    let result=detach_then_unlock!(
        verus_exec_expr!(locked_count(held.0,Tracked(&rest),Tracked(held.1.borrow()),Tracked(&mut *vs))),
        verus_exec_expr!(slot.borrow_mut(Tracked(&mut entry))),
        verus_exec_expr!({
            proof {observed=vs@;}
            unlock::<T>(lock,Tracked(&mut *g),Tracked(entry),Tracked(&mut *vs));
        }));
    assert(result.is_some());
    let (p,t)=result.unwrap();
    assert(g.stored.is_some());
    proof {
        ThreadView::contains_trans(observed,debited,acquired);
        handoff(g,old(vs)@,published(old(g)),acquired,observed,vs@);
        ThreadView::contains_trans(vs@,observed,debited);
        assert forall|v:ThreadView| #[trigger] payload.seen.contains(v) implies vs@.contains(v) by {
            ThreadView::contains_trans(vs@,debited,v);
        }
    }
    (p,Tracked(rest),t)
}
}
