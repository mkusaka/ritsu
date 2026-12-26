// Placement may run after another thread has completed both seals.
// This is a pending reservation, not a new admission after closure.
include!("box_drain_return.rs");
verus! {
fn late_placement<T>(q:&Queue<T>,id:u8,local:bool,b:Owned<T>,
    Tracked(p):Tracked<&mut Pointers<T>>,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(r):Tracked<Reservation>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(put):Ghost<Rmw<*mut T>>,Ghost(base):Ghost<nat>,Ghost(initial):Ghost<ThreadView>,
    Ghost(initialized):Ghost<ThreadView>)->(out:(Option<u64>,Tracked<Lease>))
    requires closing(*old(s)),capacity(old(s)),mirrors(&q.slots,*old(p),&old(s).b),
        reserved(&old(s).b,id,&r),old(s).b.layout==layout(q),old(vs)@.contains(put.end),
        put.after.loc()==old(s).b.layout.slots[id],valid(put),put.order==exchange(),
        put.start.contains(r.event.end),allocated(b.ptr,&b.perm@),put.next==b.ptr,put.start.contains(initialized),
        if old(s).b.cells.dom().contains(id) {old(s).b.cells[id].last.after==put.before}
        else {put.before.hist().is_singleton(base,(ptr_null_mut::<T>(),initial))},
    ensures closing(*final(s)),capacity(final(s)),mirrors(&q.slots,*final(p),&final(s).b),
        follows(*old(s),*final(s),Some(id)),debt(final(s).b.ledger.auth@)+1==debt(old(s).b.ledger.auth@),
        final(s).b.layout==layout(q),held(&final(s).b.ledger,&out.1@,id,Phase::Initialized),
        final(s).b.cells.dom().contains(id),final(s).b.cells[id].last==put,
        final(s).b.cells[id].value.unwrap().payload==b.perm@,
{
    let result=enqueue(&q.slots,&q.fifo,id,local,b,Tracked(p),Tracked(&mut *s),Tracked(r),Tracked(vs),
        Ghost(put),Ghost(base),Ghost(initial),Ghost(initialized));
    proof {one_unit(*old(s),*s,id);}
    result.unwrap_err()
}
}
