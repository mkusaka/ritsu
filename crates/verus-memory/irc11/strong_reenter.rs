// Execute a reentrant upgrade check from inside the last physical
// payload release, before returning its storage to the allocator.
include!("strong_clear.rs");
verus! {
proof fn join_callback(tracked view:&mut ViewSeen,tracked callback:ViewSeen,
    caller:ThreadView,prior:ThreadView,seen:Set<ThreadView>)
    requires old(view)@.contains(caller),old(view)@.contains(prior),
        forall|v:ThreadView| #[trigger] seen.contains(v) ==> old(view)@.contains(v),
    ensures final(view)@.contains(caller),final(view)@.contains(prior),final(view)@.contains(callback@),
        forall|v:ThreadView| #[trigger] seen.contains(v) ==> final(view)@.contains(v),
{
    let returned=view@;
    let observed=callback@;
    *view=view.join(callback);
    ThreadView::join_contains(returned,observed);
    assert(view@.contains(observed));
    ThreadView::contains_trans(view@,returned,caller);
    ThreadView::contains_trans(view@,returned,prior);
    assert forall|v:ThreadView| #[trigger] seen.contains(v) implies view@.contains(v) by {
        ThreadView::contains_trans(view@,returned,v);
    }
}
type Callback<T>=(T,Tracked<Gate<T>>,Tracked<ViewSeen>);
spec fn checked_callback<T>(x:Callback<T>,v:T,lock:&AtomicUsize,roots:&Pool<Slot<T>>,visible:ThreadView)->bool {
    x.0==v && ready(lock,&x.1@,roots) && x.1@.snapshot.value().is_none()
        && published(&x.1@).contains(visible) && x.2@@.contains(visible)
}
spec fn released<T>(x:(T,Tracked<Gate<T>>,Tracked<ViewSeen>,Ghost<ThreadView>),v:T,
    lock:&AtomicUsize,roots:&Pool<Slot<T>>,prior:ThreadView,origin:ThreadView,seen:Set<ThreadView>)->bool {
    &&& x.0==v && ready(lock,&x.1@,roots) && x.1@.snapshot.value().is_none()
    &&& published(&x.1@).contains(prior)
    &&& x.2@@.contains(x.3@) && x.2@@.contains(origin) && x.2@@.contains(prior)
    &&& forall|u:ThreadView| #[trigger] seen.contains(u) ==> x.2@@.contains(u)
}
fn reenter<T>(owner:*mut Allocation<T>,a:*mut Allocation<Slot<T>>,lock:&AtomicUsize,
    Tracked(g):Tracked<Gate<T>>,Tracked(roots):Tracked<&Pool<Slot<T>>>,
    Tracked(root):Tracked<&Share<Slot<T>>>,Tracked(weak):Tracked<&Share<Slot<T>>>,
    Tracked(payload):Tracked<Pool<T>>,Tracked(active):Tracked<Share<T>>,Tracked(caller):Tracked<ViewSeen>)
    ->(out:(T,Tracked<Gate<T>>,Tracked<ViewSeen>,Ghost<ThreadView>))
    requires linked(a,roots),owns(roots,root),owns(roots,weak),ready(lock,&g,roots),
        anchor_link(&payload,&g.snapshot),owns(&payload,&active),payload.n==2,
        g.snapshot.value().unwrap().0==owner,
    ensures released(out,payload.credit.resource().value().value,lock,roots,published(&g),caller@,payload.seen),
{
    let tracked mut state=g;
    let tracked mut view=caller;
    let (p,rest,last)=clear(owner,a,lock,Tracked(&mut state),Tracked(roots),Tracked(root),
        Tracked(payload),Tracked(active),Tracked(&mut view));
    let ghost detached=view@;
    let ghost visible=published(&state);
    let (result,retired,Tracked(callback))=release(p,rest,last,Tracked(&mut view),move |v:T| -> (x:Callback<T>)
        ensures checked_callback(x,v,lock,roots,visible),
    {
        let tracked mut callback=ViewSeen::new();
        let tracked mut nested=state;
        let closed=locked_denied(a,lock,Tracked(&mut nested),Tracked(roots),Tracked(weak),Tracked(&mut callback));
        assert(closed);
        proof {ThreadView::contains_trans(callback@,visible,detached);}
        (v,Tracked(nested),Tracked(callback))
    }).unwrap();
    proof {
        ThreadView::contains_trans(published(&retired@),visible,published(&g));
        ThreadView::contains_trans(view@,detached,caller@);
        ThreadView::contains_trans(view@,detached,published(&g));
        assert forall|v:ThreadView| #[trigger] payload.seen.contains(v) implies view@.contains(v) by {
            ThreadView::contains_trans(view@,detached,v);
        }
    }
    let ghost observed=callback@;
    proof {join_callback(&mut view,callback,caller@,published(&g),payload.seen);}
    (result,retired,Tracked(view),Ghost(observed))
}
}
