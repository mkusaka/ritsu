// Compose acquisition, the physical upgrade path and unlock, including
// provisional-credit rollback and detached observers.
include!("strong_busy.rs");
verus! {
spec fn ready<T>(lock:&AtomicUsize,s:&Gate<T>,roots:&Pool<Slot<T>>)->bool {
    guarded(lock,s) && s.stored.is_some() && protects(roots,&s.snapshot)
}
proof fn handoff<T>(s:&Gate<T>,start:ThreadView,prior:ThreadView,
    acquired:ThreadView,last:ThreadView,end:ThreadView)
    requires acquired.contains(start),acquired.contains(prior),last.contains(acquired),
        end.contains(last),published(s).contains(end),
    ensures end.contains(start),end.contains(prior),published(s).contains(prior),
{
    ThreadView::contains_trans(end,last,acquired);
    ThreadView::contains_trans(end,acquired,start);
    ThreadView::contains_trans(end,acquired,prior);
    ThreadView::contains_trans(published(s),end,prior);
}

proof fn rollback_view<T>(before:&Pool<T>,after:&Pool<T>,acquired:ThreadView,origin:ThreadView)
    requires rollback_recorded(before,after,acquired),acquired.contains(origin),
    ensures rollback_recorded(before,after,origin),
{
    if after.count!=before.count {
        let v=choose|v:ThreadView| #[trigger] after.seen.contains(v) && v.contains(acquired);
        ThreadView::contains_trans(v,acquired,origin);
    }
}
fn locked_upgrade<T>(a:*mut Allocation<Slot<T>>,lock:&AtomicUsize,Tracked(g):Tracked<&mut Gate<T>>,
    Tracked(roots):Tracked<Pool<Slot<T>>>,Tracked(weak):Tracked<&Share<Slot<T>>>,
    Tracked(payload):Tracked<&mut Pool<T>>,Tracked(vs):Tracked<&mut ViewSeen>,contenders:usize,budgets:(usize,usize))
    ->(out:(Tracked<Pool<Slot<T>>>,Option<Pair<T>>))
    requires linked(a,&roots),owns(&roots,weak),ready(lock,old(g),&roots),
        anchor_link(old(payload),&old(g).snapshot),
    ensures linked(a,&out.0@),owns(&out.0@,weak),ready(lock,final(g),&out.0@),
        final(g).snapshot==old(g).snapshot,published(final(g)).contains(published(old(g))),
        out.0@.credit.resource()==roots.credit.resource(),out.0@.free==roots.free,
        roots.seen.subset_of(out.0@.seen),anchor_link(final(payload),&final(g).snapshot),
        final(payload).credit.resource()==old(payload).credit.resource(),
        final(payload).seen==old(payload).seen,final(payload).free==old(payload).free,
        final(vs)@.contains(old(vs)@),final(vs)@.contains(published(old(g))),
        match out.1 {
            None=>out.0@.n==roots.n && final(payload).n==old(payload).n
                && rollback_recorded(&roots,&out.0@,old(vs)@)
                && rollback_recorded(&roots,&out.0@,published(old(g))),
            Some((r,p,t))=>out.0@.n==roots.n+1 && final(payload).n==old(payload).n+1
                && owns(&out.0@,&r@) && owns(final(payload),&t@) && p==old(g).snapshot.value().unwrap().0,
        },
{
    let entry=acquire::<T>(lock,Tracked(&mut *g),Tracked(&mut *vs)).unwrap();
    let ghost acquired=vs@;
    let result=upgrade(a,Tracked(roots),Tracked(weak),Tracked(entry.borrow()),Tracked(payload),Tracked(&mut *vs),budgets);
    proof {
        if result.1.is_none() {
            rollback_view(&roots,&result.0@,acquired,old(vs)@);
            rollback_view(&roots,&result.0@,acquired,published(old(g)));
        }
    }
    let ghost last=vs@;
    busy::<T>(lock,Tracked(&mut *g),contenders);
    assert(g.last==old(g).last+1+contenders);
    unlock::<T>(lock,Tracked(&mut *g),entry,Tracked(&mut *vs));
    assert(g.stored.is_some());
    proof {handoff(g,old(vs)@,published(old(g)),acquired,last,vs@);}
    result
}

fn locked_denied<T>(a:*mut Allocation<Slot<T>>,lock:&AtomicUsize,Tracked(g):Tracked<&mut Gate<T>>,
    Tracked(roots):Tracked<&Pool<Slot<T>>>,Tracked(weak):Tracked<&Share<Slot<T>>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:bool)
    requires ready(lock,old(g),roots),linked(a,roots),owns(roots,weak),old(g).snapshot.value().is_none(),
    ensures out,ready(lock,final(g),roots),final(g).snapshot==old(g).snapshot,
        final(g).last==old(g).last+2,
        final(vs)@.contains(old(vs)@),final(vs)@.contains(published(old(g))),
        published(final(g)).contains(published(old(g))),
{
    let entry=acquire::<T>(lock,Tracked(&mut *g),Tracked(&mut *vs)).unwrap();
    let ghost acquired=vs@;
    let closed=denied(a,Tracked(roots),Tracked(weak),Tracked(entry.borrow()));
    unlock::<T>(lock,Tracked(&mut *g),entry,Tracked(&mut *vs));
    assert(g.stored.is_some());
    proof {
        ThreadView::contains_refl(acquired);
        handoff(g,old(vs)@,published(old(g)),acquired,acquired,vs@);
    }
    closed
}
}
