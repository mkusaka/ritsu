// The payload has gone away, but every surviving observer can still
// reach the anchor. Exercise a late upgrade from each actual weak share
// and preserve the resulting thread views for physical release.
include!("strong_reenter.rs");
verus! {
fn denials<T>(p:*mut Allocation<Slot<T>>,lock:&AtomicUsize,Tracked(g):Tracked<&mut Gate<T>>,
    Tracked(roots):Tracked<&Pool<Slot<T>>>,Tracked(weak):Tracked<&Map<nat,Share<Slot<T>>>>,
    Tracked(remote):Tracked<&Map<nat,ViewSeen>>,mut count:usize)->(out:Tracked<Map<nat,ViewSeen>>)
    requires linked(p,roots),ready(lock,old(g),roots),old(g).snapshot.value().is_none(),
        weak.dom()==remote.dom(),weak.dom().len()==count,
        forall|i:nat| #[trigger] weak.dom().contains(i) ==> owns(roots,&weak[i]),
    ensures ready(lock,final(g),roots),final(g).snapshot==old(g).snapshot,
        final(g).last==old(g).last+2*remote.dom().len(),out@.dom()==remote.dom(),
        forall|i:nat| #[trigger] remote.dom().contains(i) ==> out@[i]@.contains(remote[i]@)
            && out@[i]@.contains(published(old(g))),
{
    let ghost mut todo=remote.dom();
    let tracked mut checked=Map::<nat,ViewSeen>::tracked_empty();
    proof {ThreadView::contains_refl(published(g));}
    while count>0
        invariant
            linked(p,roots),ready(lock,g,roots),g.snapshot==old(g).snapshot,
            g.snapshot.value().is_none(),
            g.last+2*count==old(g).last+2*remote.dom().len(),published(g).contains(published(old(g))),
            weak.dom()==remote.dom(),todo.len()==count,todo.subset_of(remote.dom()),
            checked.dom()==remote.dom().difference(todo),
            forall|i:nat| #[trigger] weak.dom().contains(i) ==> owns(roots,&weak[i]),
            forall|i:nat| #[trigger] checked.dom().contains(i) ==> checked[i]@.contains(remote[i]@)
                && checked[i]@.contains(published(old(g))),
        decreases count,
    {
        let ghost i=todo.choose();
        let ghost prior=published(g);
        let ghost before=g.last;
        let tracked mut view=*remote.tracked_borrow(i);
        let closed=locked_denied(p,lock,Tracked(&mut *g),Tracked(roots),Tracked(weak.tracked_borrow(i)),Tracked(&mut view));
        assert(closed);
        assert(g.last==before+2);
        proof {
            ThreadView::contains_trans(view@,prior,published(old(g)));
            ThreadView::contains_trans(published(g),prior,published(old(g)));
            todo=todo.remove(i);
            checked.tracked_insert(i,view);
            assert(checked.dom() =~= remote.dom().difference(todo));
        }
        count-=1;
    }
    assert(todo.is_empty());
    assert(checked.dom() =~= remote.dom());
    Tracked(checked)
}
}
