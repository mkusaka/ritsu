// Repeated guarded root-first upgrades with a retained active owner.
// Each attempt can lose either comparison independently.
include!("strong_excursion.rs");
verus! {
proof fn compose<T>(a:&Pool<T>,b:&Pool<T>,c:&Pool<T>)
    requires restored(a,b),restored(b,c),
    ensures restored(a,c),
{
    assert(a.seen.subset_of(c.seen));
}
fn churn<T>(a:*mut Allocation<Slot<T>>,lock:&AtomicUsize,Tracked(g):Tracked<&mut Gate<T>>,
    Tracked(roots):Tracked<Pool<Slot<T>>>,Tracked(weak):Tracked<&Share<Slot<T>>>,
    Tracked(payload):Tracked<Pool<T>>,Tracked(vs):Tracked<&mut ViewSeen>,limit:usize,contenders:usize,budgets:(usize,usize))
    ->(out:(Tracked<Pool<Slot<T>>>,Tracked<Pool<T>>,usize))
    requires linked(a,&roots),owns(&roots,weak),ready(lock,old(g),&roots),
        anchor_link(&payload,&old(g).snapshot),payload.n==2,roots.n==2,
    ensures linked(a,&out.0@),restored(&roots,&out.0@),restored(&payload,&out.1@),
        ready(lock,final(g),&out.0@),anchor_link(&out.1@,&final(g).snapshot),
        *final(g).snapshot.value()==*old(g).snapshot.value(),out.2<=limit,
        final(vs)@.contains(old(vs)@),published(final(g)).contains(published(old(g))),
{
    let tracked mut current=roots;
    let tracked mut owners=payload;
    let mut successes=0usize;
    let mut attempts=limit;
    proof {ThreadView::contains_refl(vs@);ThreadView::contains_refl(published(g));}
    while attempts>0
        invariant
            linked(a,&current),owns(&current,weak),current.n==2,owners.n==2,
            restored(&roots,&current),restored(&payload,&owners),
            ready(lock,g,&current),anchor_link(&owners,&g.snapshot),
            *g.snapshot.value()==*old(g).snapshot.value(),
            attempts+successes<=limit,
            vs@.contains(old(vs)@),published(g).contains(published(old(g))),
        decreases attempts,
    {
        let ghost prior=current;
        let ghost before=owners;
        let ghost seen=vs@;
        let ghost previous=published(g);
        let (Tracked(after),Tracked(live),success)=excursion(a,lock,Tracked(&mut *g),Tracked(current),
            Tracked(weak),Tracked(owners),Tracked(&mut *vs),contenders,budgets);
        proof {
            compose(&roots,&prior,&after);
            compose(&payload,&before,&live);
            ThreadView::contains_trans(vs@,seen,old(vs)@);
            ThreadView::contains_trans(published(g),previous,published(old(g)));
            current=after;
            owners=live;
        }
        attempts-=1;
        if success {successes+=1;}
    }
    (Tracked(current),Tracked(owners),successes)
}
}
