// A successful weak upgrade yields two physical credits. Dereference
// the payload, then release those credits in production order.
include!("strong_peer.rs");
verus! {
spec fn restored<T>(before:&Pool<T>,after:&Pool<T>)->bool {
    &&& before.n==after.n && before.credit.id()==after.credit.id()
    &&& before.credit.resource()==after.credit.resource() && before.free==after.free
    &&& before.seen.subset_of(after.seen)
}
fn excursion<T>(a:*mut Allocation<Slot<T>>,lock:&AtomicUsize,Tracked(g):Tracked<&mut Gate<T>>,
    Tracked(roots):Tracked<Pool<Slot<T>>>,Tracked(weak):Tracked<&Share<Slot<T>>>,
    Tracked(payload):Tracked<Pool<T>>,Tracked(vs):Tracked<&mut ViewSeen>,contenders:usize,budgets:(usize,usize))
    ->(out:(Tracked<Pool<Slot<T>>>,Tracked<Pool<T>>,bool))
    requires linked(a,&roots),owns(&roots,weak),ready(lock,old(g),&roots),
        anchor_link(&payload,&old(g).snapshot),payload.n==2,roots.n==2,
    ensures linked(a,&out.0@),restored(&roots,&out.0@),restored(&payload,&out.1@),
        ready(lock,final(g),&out.0@),anchor_link(&out.1@,&final(g).snapshot),
        *final(g).snapshot.value()==*old(g).snapshot.value(),
        final(vs)@.contains(old(vs)@),published(final(g)).contains(published(old(g))),
{
    let tracked mut live=payload;
    let (Tracked(current),pair)=locked_upgrade(a,lock,Tracked(&mut *g),Tracked(roots),
        Tracked(weak),Tracked(&mut live),Tracked(&mut *vs),contenders,budgets);
    let Some((root,p,owner))=pair else {return (Tracked(current),Tracked(live),false);};
    let ghost up=vs@;
    let ghost locked=published(g);
    proof {owner.borrow().agree(&live.credit);}
    let value=&ptr_ref(p as *const Allocation<T>,Tracked(owner.borrow().borrow())).value;
    assert(*value==payload.credit.resource().value().value);
    let rest=drop_peer(a,lock,Tracked(&mut *g),Tracked(&current),Tracked(root.borrow()),p,
        Tracked(live),owner,Tracked(&mut *vs));
    let ghost returned=vs@;
    let final_roots=release(a,Tracked(current),root,Tracked(&mut *vs),|_ignored:Slot<T>| ()).unwrap_err();
    proof {
        ThreadView::contains_trans(vs@,returned,up);
        ThreadView::contains_trans(vs@,up,old(vs)@);
        ThreadView::contains_trans(published(g),locked,published(old(g)));
        assert(roots.seen.subset_of(current.seen));
        assert(roots.seen.subset_of(final_roots@.seen));
    }
    (final_roots,rest,true)
}
}
