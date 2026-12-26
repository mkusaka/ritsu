// One external active owner survives the upgraded peer. The fast
// decrement and a lost comparison followed by the locked decrement
// must both preserve the anchor's own payload share.
include!("strong_owner.rs");
verus! {
spec fn peer_done<T>(old:&Pool<T>,s:&Pool<T>,g:&Gate<T>)->bool {
    &&& anchor_link(s,&g.snapshot) && s.n==2
    &&& s.credit.id()==old.credit.id() && s.credit.resource()==old.credit.resource()
    &&& s.free==old.free && old.seen.subset_of(s.seen)
}
fn drop_peer<T>(a:*mut Allocation<Slot<T>>,lock:&AtomicUsize,Tracked(g):Tracked<&mut Gate<T>>,
    Tracked(roots):Tracked<&Pool<Slot<T>>>,Tracked(root):Tracked<&Share<Slot<T>>>,
    p:*mut Allocation<T>,Tracked(payload):Tracked<Pool<T>>,Tracked(peer):Tracked<Share<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Tracked<Pool<T>>)
    requires linked(a,roots),owns(roots,root),ready(lock,old(g),roots),
        anchor_link(&payload,&old(g).snapshot),old(g).snapshot.value().unwrap().0==p,
        owns(&payload,&peer),payload.n==3,
    ensures ready(lock,final(g),roots),peer_done(&payload,&out@,final(g)),
        *final(g).snapshot.value()==*old(g).snapshot.value(),
        final(vs)@.contains(old(vs)@),published(final(g)).contains(published(old(g))),
{
    let tracked mut live=payload;
    let candidate=try_shared_release(p,Tracked(&mut live),Tracked(peer),Tracked(&mut *vs));
    release_or_lock!(candidate,verus_exec_expr!({
        assert(live.n==2);
        proof {ThreadView::contains_refl(published(g));}
        Tracked(live)
    }),active=>verus_exec_expr!({
        let ghost attempted=vs@;
        let rest=settle_peer(a,lock,Tracked(g),Tracked(roots),Tracked(root),p,Tracked(live),active,Tracked(&mut *vs));
        proof {ThreadView::contains_trans(vs@,attempted,old(vs)@);}
        rest
    }))
}

// The locked path consumes exactly the share returned by a failed
// probe. A successful upgrade can have intervened since that probe.
fn settle_peer<T>(a:*mut Allocation<Slot<T>>,lock:&AtomicUsize,Tracked(g):Tracked<&mut Gate<T>>,
    Tracked(roots):Tracked<&Pool<Slot<T>>>,Tracked(root):Tracked<&Share<Slot<T>>>,
    p:*mut Allocation<T>,Tracked(payload):Tracked<Pool<T>>,Tracked(peer):Tracked<Share<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Tracked<Pool<T>>)
    requires linked(a,roots),owns(roots,root),ready(lock,old(g),roots),
        anchor_link(&payload,&old(g).snapshot),old(g).snapshot.value().unwrap().0==p,
        owns(&payload,&peer),payload.n==3,
    ensures ready(lock,final(g),roots),peer_done(&payload,&out@,final(g)),
        *final(g).snapshot.value()==*old(g).snapshot.value(),
        final(vs)@.contains(old(vs)@),final(vs)@.contains(published(old(g))),published(final(g)).contains(published(old(g))),
{
    let Tracked(mut entry)=acquire::<T>(lock,Tracked(&mut *g),Tracked(&mut *vs)).unwrap();
    let ghost acquired=vs@;
    proof {root.agree(&roots.credit);}
    let slot=&ptr_ref(a as *const Allocation<Slot<T>>,Tracked(root.borrow())).value;
    let Tracked(rest)=release(p,Tracked(payload),Tracked(peer),Tracked(&mut *vs),|_ignored:T| ()).unwrap_err();
    let ghost debited=vs@;
    let held=slot.borrow(Tracked(&entry)).as_ref().unwrap();
    let ghost checked;
    let removed=detach_then_unlock!(
        verus_exec_expr!(locked_count(p,Tracked(&rest),Tracked(held.1.borrow()),Tracked(&mut *vs))),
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
    Tracked(rest)
}
}
