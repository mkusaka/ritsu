// Keep the closed gate and protected slot alive for an arbitrary
// nonempty set of weak observers. The last release consumes both.
include!("strong_denials.rs");
verus! {
fn finish_gate<T>(lock:AtomicUsize,Tracked(g):Tracked<Gate<T>>)->(out:Tracked<Permit<T>>)
    requires guarded(&lock,&g),g.stored.is_some(),
    ensures out@==g.snapshot,
{
    let (tag,_,Ghost(stamp))=lock.into_inner(Tracked(g.points));
    assert(g.points.hist().contains_timestamp(g.last));
    assert(g.points.hist().contains_timestamp(stamp));
    assert(stamp==g.last);
    assert(tag==1);
    Tracked(g.stored.tracked_unwrap())
}

fn retire<T>(owner:*mut Allocation<T>,p:*mut Allocation<Slot<T>>,lock:AtomicUsize,Tracked(g):Tracked<Gate<T>>,
    Tracked(roots):Tracked<Pool<Slot<T>>>,Tracked(root):Tracked<Share<Slot<T>>>,
    Tracked(payload):Tracked<Pool<T>>,Tracked(active):Tracked<Share<T>>,Tracked(caller):Tracked<ViewSeen>,
    Tracked(weak):Tracked<Map<nat,Share<Slot<T>>>>,Tracked(remote):Tracked<Map<nat,ViewSeen>>,
    count:usize,Ghost(schedule):Ghost<Suffix>,Ghost(i):Ghost<nat>)->(out:(T,Tracked<ViewSeen>,Ghost<ThreadView>))
    requires linked(p,&roots),owns(&roots,&root),ready(&lock,&g,&roots),
        anchor_link(&payload,&g.snapshot),owns(&payload,&active),payload.n==2,
        g.snapshot.value().unwrap().0==owner,
        roots.n==count+1,count>0,weak.dom().contains(i),
        service(schedule),weak.dom()==(schedule.state)(0).live,weak.dom()==remote.dom(),
        weak.dom().len()==count,
        forall|j:nat| #[trigger] weak.dom().contains(j) ==> owns(&roots,&weak[j]),
    ensures out.0==payload.credit.resource().value().value,out.1@@.contains(caller@),
        out.1@@.contains(published(&g)),out.1@@.contains(out.2@),
        forall|j:nat| #[trigger] remote.dom().contains(j) ==> out.1@@.contains(remote[j]@),
        forall|v:ThreadView| #[trigger] payload.seen.contains(v) ==> out.1@@.contains(v),
        forall|v:ThreadView| #[trigger] roots.seen.contains(v) ==> out.1@@.contains(v),
{
    let (result,closed,Tracked(mut view),callback)=reenter(owner,p,&lock,Tracked(g),Tracked(&roots),Tracked(&root),
        Tracked(weak.tracked_borrow(i)),Tracked(payload),Tracked(active),Tracked(caller));
    let ghost detached=view@;
    let Tracked(rest)=release(p,Tracked(roots),Tracked(root),Tracked(&mut view),
        |_ignored:Slot<T>| ()).unwrap_err();
    let ghost cell=rest.credit.resource().value().value;
    let Tracked(mut gate)=closed;
    let Tracked(seen)=denials(p,&lock,Tracked(&mut gate),Tracked(&rest),Tracked(&weak),Tracked(&remote),count);
    let (_,Tracked(last))=drain(p,Tracked(rest),Tracked(weak),Tracked(seen),count,Ghost(schedule),
        move |s:Slot<T>| requires s==cell, {
            let permission=finish_gate::<T>(lock,Tracked(gate));
            let retired=s.into_inner(permission);
            assert(retired.is_none());
        });
    proof {
        assert(rest.seen.contains(detached));
        assert forall|j:nat| #[trigger] remote.dom().contains(j) implies last@.contains(remote[j]@) by {
            ThreadView::contains_trans(last@,seen[j]@,remote[j]@);
        }
        assert(last@.contains(detached));
        ThreadView::contains_trans(last@,detached,caller@);
        ThreadView::contains_trans(last@,detached,callback@);
        ThreadView::contains_trans(last@,detached,published(&g));
        assert forall|v:ThreadView| #[trigger] roots.seen.contains(v) implies last@.contains(v) by {
            assert(rest.seen.contains(v));
        }
        assert forall|v:ThreadView| #[trigger] payload.seen.contains(v) implies last@.contains(v) by {
            ThreadView::contains_trans(last@,detached,v);
        }
    }
    (result,Tracked(last),callback)
}
}
