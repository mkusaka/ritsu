// The last active owner loses its unlocked probe at count two. A
// different thread acquires the anchor and upgrades before the original
// owner can lock. The pending release must leave this new owner alive.
include!("strong_concurrent.rs");
verus! {
type Pending<T>=(Tracked<Pool<Slot<T>>>,Tracked<Share<Slot<T>>>,
    Tracked<Pool<T>>,Tracked<Share<T>>,Tracked<ViewSeen>);

fn takeover<T>(a:*mut Allocation<Slot<T>>,p:*mut Allocation<T>,lock:&AtomicUsize,
    Tracked(g):Tracked<&mut Gate<T>>,Tracked(roots):Tracked<Pool<Slot<T>>>,
    Tracked(root):Tracked<Share<Slot<T>>>,Tracked(payload):Tracked<Pool<T>>,
    Tracked(active):Tracked<Share<T>>,Tracked(caller):Tracked<ViewSeen>,
    Tracked(weak):Tracked<&Share<Slot<T>>>,Tracked(observer):Tracked<&mut ViewSeen>,rounds:usize,budgets:(usize,usize))
    ->(out:Pending<T>)
    requires linked(a,&roots),owns(&roots,&root),owns(&roots,weak),ready(lock,old(g),&roots),
        anchor_link(&payload,&old(g).snapshot),old(g).snapshot.value().unwrap().0==p,
        owns(&payload,&active),payload.n==2,roots.n>=2,
    ensures linked(a,&out.0@),restored(&roots,&out.0@),restored(&payload,&out.2@),
        ready(lock,final(g),&out.0@),anchor_link(&out.2@,&final(g).snapshot),
        *final(g).snapshot.value()==*old(g).snapshot.value(),
        owns(&out.0@,&out.1@),owns(&out.2@,&out.3@),
        final(observer)@.contains(old(observer)@),
        out.4@@.contains(caller@) || exists|v:ThreadView| #[trigger] out.0@.seen.contains(v) && v.contains(caller@),
{
    let tracked mut original=caller;
    let tracked mut owners=payload;
    let pending=last_probe(p,Tracked(&mut owners),Tracked(active),Tracked(&mut original));
    let ghost attempted=original@;
    let (Tracked(current),replacement)=locked_upgrade(a,lock,Tracked(&mut *g),Tracked(roots),
        Tracked(weak),Tracked(&mut owners),Tracked(&mut *observer),0,budgets);
    let Some((new_root,ptr,new_share))=replacement else {
        // The original caller still owns the only active share and
        // resumes directly at the locked final decrement.
        return (Tracked(current),Tracked(root),Tracked(owners),pending,Tracked(original));
    };
    let ghost upgraded=observer@;
    let (Tracked(current),Tracked(mut surviving))=during_release(a,p,lock,Tracked(&mut *g),
        Tracked(current),Tracked(&root),Tracked(owners),pending,Tracked(&mut original),
        Tracked(new_root.borrow()),Tracked(new_share.borrow()),Tracked(&mut *observer),rounds,budgets);
    proof {
        ThreadView::contains_trans(observer@,upgraded,old(observer)@);
        assert(roots.seen.subset_of(current.seen));
    }
    let ghost settled=original@;
    let rest=release(a,Tracked(current),Tracked(root),Tracked(&mut original),|_unused:Slot<T>| ()).unwrap_err();
    assert(rest@.n==roots.n);
    proof {
        assert(rest@.seen.contains(settled));
        ThreadView::contains_trans(settled,attempted,caller@);
        assert(roots.seen.subset_of(rest@.seen));
        new_share.borrow().agree(&surviving.credit);
    }
    // Exercise the real surviving pointer after the predecessor has
    // released both its credits. Only then begin the new last drop.
    let value=&ptr_ref(ptr as *const Allocation<T>,Tracked(new_share.borrow().borrow())).value;
    assert(*value==payload.credit.resource().value().value);
    let tracked mut successor=*observer;
    let next=last_probe(ptr,Tracked(&mut surviving),new_share,Tracked(&mut successor));
    (rest,new_root,Tracked(surviving),next,Tracked(successor))
}
}
