// The pointer timestamp is derived from the winning ticket history.
// No address comparison selects a generation.
include!("box_raw.rs");
include!("../proofs/support/slot_route.rs");
include!("../proofs/support/history_origin.rs");
include!("../proofs/support/latest_grant.rs");

verus! {
proof fn next_pointer<T>(a:Rmw<*mut T>,b:Rmw<*mut T>)
    requires valid(a),valid(b),a.after==b.before,a.order==exchange(),b.order==exchange(),
        a.after.hist().is_max_timestamp(a.op.load_timestamp+1),b.start.contains(a.end),
    ensures adjacent(a,b),b.previous==a.next,
{
    b.before.get_timestamp_monotonic(b.start,a.end);
    assert(b.before.hist().contains_timestamp(b.op.load_timestamp));
    assert(b.op.load_timestamp==a.op.load_timestamp+1);
    link(a,b);
}

fn routed_take<T>(p:*mut T,Tracked(b):Tracked<Published<T>>,Ghost(take):Ghost<Rmw<*mut T>>,
    Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(id):Ghost<u8>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)
    ->(out:T)
    requires id<7,chain(q,0,j),!ticket(id)(q[0].previous),removed(q[j],ticket(id)),
        newest(q,ticket(id),i,j),q[i].order==commit(),q[j].order==commit(),
        occupied(&b),q[i].start.contains(b.put.end),take.start.contains(q[j].end),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        b.put.after==take.before,b.put.after.hist().is_max_timestamp(b.put.op.load_timestamp+1),
    ensures out==b.payload.body.value(),p==b.put.next,take.end.contains(b.initialized),
        source(q,ticket(id),i,j),adjacent(b.put,take),
        forall|k:int| #[trigger] source(q,ticket(id),k,j) ==> k==i,
{
    proof {
        latest_grant(q,ticket(id),0,i,j);
        published(q,i,j,b.put.end);
        ThreadView::contains_trans(take.start,q[j].end,b.put.end);
        next_pointer(b.put,take);
    }
    claim(p,Tracked(b),Ghost(take))
}
}

verus! {
proof fn routed_put<T>(tracked b:RawBox<T>,prior:Rmw<*mut T>,put:Rmw<*mut T>,
    m:Seq<Rmw<u8>>,id:u8,start:int,i:int,j:int,initialized:ThreadView)
    ->(tracked out:Published<T>)
    requires id<7,start<=i,chain(m,start,j),!bit(id)(m[start].previous),removed(m[j],bit(id)),
        newest(m,bit(id),i,j),m[i].order==recycle_order(),m[j].order==reserve_order(),
        prior.next==ptr_null_mut::<T>(),m[i].start.contains(prior.end),put.start.contains(m[j].end),
        valid(prior),valid(put),prior.order==exchange(),put.order==exchange(),
        prior.after==put.before,prior.after.hist().is_max_timestamp(prior.op.load_timestamp+1),
        allocated(put.next,&b),put.start.contains(initialized),
    ensures occupied(&out),out.put==put,out.initialized==initialized,out.payload==b,
        adjacent(prior,put),source(m,bit(id),i,j),
        forall|k:int| #[trigger] source(m,bit(id),k,j) ==> k==i,
{
    latest_grant(m,bit(id),start,i,j);
    recycle(m,i,j,prior.end);
    ThreadView::contains_trans(put.start,m[j].end,prior.end);
    next_pointer(prior,put);
    publish(b,put,initialized)
}
}
