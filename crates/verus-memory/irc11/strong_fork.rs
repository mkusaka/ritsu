// Direct owner cloning needs no anchor lock. Preserve the original
// borrow even if either retain fails. A provisional anchor is released
// before returning or unwinding from a payload retain failure.
include!("strong_fanout.rs");
verus! {
fn fork<T>(a:*mut Allocation<Slot<T>>,p:*mut Allocation<T>,lock:&AtomicUsize,
    Tracked(g):Tracked<&mut Gate<T>>,Tracked(roots):Tracked<Pool<Slot<T>>>,
    Tracked(root):Tracked<&Share<Slot<T>>>,Tracked(payload):Tracked<Pool<T>>,
    Tracked(active):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,budgets:(usize,usize))
    ->(out:(Tracked<Pool<Slot<T>>>,Tracked<Pool<T>>))
    requires linked(a,&roots),owns(&roots,root),ready(lock,old(g),&roots),
        anchor_link(&payload,&old(g).snapshot),old(g).snapshot.value().unwrap().0==p,
        owns(&payload,active),payload.n==2,roots.n==2,
    ensures linked(a,&out.0@),restored(&roots,&out.0@),restored(&payload,&out.1@),
        ready(lock,final(g),&out.0@),anchor_link(&out.1@,&final(g).snapshot),
        *final(g).snapshot.value()==*old(g).snapshot.value(),
        final(vs)@.contains(old(vs)@),published(final(g)).contains(published(old(g))),
{
    let tracked mut current=roots;
    let tracked mut live=payload;
    proof {ThreadView::contains_refl(published(g));}
    let source=Some(p);
    let ghost reserved;
    let (anchor,owner)=upgrade_pair!(source,stored,verus_exec_expr!({
        let Some(next)=try_clone(a,Tracked(&mut current),Tracked(root),Tracked(&mut *vs),budgets.0)
            else {return (Tracked(current),Tracked(live));};
        proof {reserved=vs@;}
        next
    }),verus_exec_expr!({
        assert(current.n==roots.n+1);
        try_clone(*stored,Tracked(&mut live),Tracked(active),Tracked(&mut *vs),budgets.1)
    })).unwrap();
    proof {ThreadView::contains_trans(vs@,reserved,old(vs)@);}
    if let Some(credit)=owner {
        let ghost retained=vs@;
        let Tracked(after)=drop_peer(a,lock,Tracked(&mut *g),Tracked(&current),
            Tracked(anchor.borrow()),p,Tracked(live),credit,Tracked(&mut *vs));
        proof {
            ThreadView::contains_trans(vs@,retained,old(vs)@);
            live=after;
        }
    }
    let ghost debited=vs@;
    let rest=release(a,Tracked(current),anchor,Tracked(&mut *vs),|_unused:Slot<T>| ()).unwrap_err();
    assert(rest@.n==roots.n);
    proof {ThreadView::contains_trans(vs@,debited,old(vs)@);}
    (rest,Tracked(live))
}
}
