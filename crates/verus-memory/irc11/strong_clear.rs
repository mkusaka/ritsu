// Last active release while holding the gate. The protected slot is
// already empty and unlocked when this operation returns the credit
// that will invoke the payload destructor.
include!("strong_locked.rs");
verus! {
// A stale snapshot can provoke an attempted CAS but cannot grant
// the unlocked debit when only the active owner and the anchor remain.
fn last_probe<T>(owner:*mut Allocation<T>,Tracked(payload):Tracked<&mut Pool<T>>,
    Tracked(active):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>)->(out:Tracked<Share<T>>)
    requires linked(owner,old(payload)),owns(old(payload),&active),old(payload).n==2,
    ensures *final(payload)==*old(payload),out@==active,final(vs)@.contains(old(vs)@),
{
    let candidate=try_shared_release(owner,Tracked(payload),Tracked(active),Tracked(vs));
    assert(candidate.is_err());
    release_or_lock!(candidate,verus_exec_expr!({assert(false);unreachable!()}),returned=>returned)
}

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
    let Tracked(mut entry)=acquire::<T>(lock,Tracked(&mut *g),Tracked(&mut *vs)).unwrap();
    let ghost acquired=vs@;
    proof {root.agree(&roots.credit);}
    let slot=&ptr_ref(a as *const Allocation<Slot<T>>,Tracked(root.borrow())).value;
    let held=slot.borrow(Tracked(&entry)).as_ref().unwrap();
    let Tracked(rest)=release(owner,Tracked(payload),Tracked(active),Tracked(&mut *vs),
        |_ignored:T| ()).unwrap_err();
    let ghost debited=vs@;
    let ghost observed;
    let result=detach_then_unlock!(
        verus_exec_expr!(locked_count(held.0,Tracked(&rest),Tracked(held.1.borrow()),Tracked(&mut *vs))),
        verus_exec_expr!(slot.borrow_mut(Tracked(&mut entry))),
        verus_exec_expr!({
            proof {observed=vs@;}
            unlock::<T>(lock,Tracked(&mut *g),Tracked(entry),Tracked(&mut *vs));
        }),
        last=>verus_exec_expr!({
            assert(g.stored.is_some());
            last
        }));
    assert(result.is_some());
    let (p,t)=result.unwrap();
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
