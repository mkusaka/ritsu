// Losing RMWs while the upgrader has the cell. Even an arbitrarily
// long finite run cannot create a second permit or erase publication.
include!("strong_guard.rs");
verus! {
fn busy<T>(lock:&AtomicUsize,Tracked(g):Tracked<&mut Gate<T>>,n:usize)
    requires guarded(lock,old(g)),old(g).stored.is_none(),
    ensures guarded(lock,final(g)),final(g).stored.is_none(),
        final(g).snapshot==old(g).snapshot,final(g).last==old(g).last+n,
        published(final(g)).contains(published(old(g))),
{
    let mut remaining=n;
    proof {ThreadView::contains_refl(published(g));}
    while remaining>0
        invariant
            guarded(lock,g),g.stored.is_none(),g.snapshot==old(g).snapshot,
            g.last+remaining==old(g).last+n,published(g).contains(published(old(g))),
        decreases remaining,
    {
        let tracked mut contender=ViewSeen::new();
        let ghost prior=published(g);
        let grant=acquire::<T>(lock,Tracked(&mut *g),Tracked(&mut contender));
        assert(grant.is_none());
        proof {
            ThreadView::contains_trans(contender@,prior,published(old(g)));
            ThreadView::contains_trans(published(g),prior,published(old(g)));
        }
        remaining-=1;
    }
}
}
