// iRC11 has no executable AtomicPtr wrapper in the pinned vstd.
// The client receives actual exchange cuts and typed raw permissions.
include!("transport.rs");
include!("../src/box_extract.rs");
include!("../proofs/support/raw_box.rs");
use vstd::raw_ptr::ptr_null_mut;

verus! {
tracked struct Published<T> {
    tracked payload:RawBox<T>,
    ghost put:Rmw<*mut T>,
    ghost initialized:ThreadView,
}
spec fn occupied<T>(b:&Published<T>)->bool {
    &&& allocated(b.put.next,&b.payload)
    &&& valid(b.put) && b.put.order==exchange()
    &&& b.put.previous==ptr_null_mut::<T>()
    &&& b.put.start.contains(b.initialized)
}
proof fn publish<T>(tracked b:RawBox<T>,put:Rmw<*mut T>,initialized:ThreadView)
    ->(tracked out:Published<T>)
    requires allocated(put.next,&b),valid(put),put.order==exchange(),
        put.previous==ptr_null_mut::<T>(),put.start.contains(initialized),
    ensures occupied(&out),out.payload==b,out.put==put,out.initialized==initialized,
{
    Published{payload:b,put,initialized}
}

fn claim<T>(p:*mut T,Tracked(b):Tracked<Published<T>>,Ghost(take):Ghost<Rmw<*mut T>>)
    ->(out:T)
    requires occupied(&b),valid(take),adjacent(b.put,take),take.order==exchange(),
        take.next==ptr_null_mut::<T>(),p==take.previous,
    ensures out==b.payload.body.value(),p==b.put.next,p.addr()!=0,take.end.contains(b.initialized),
{
    proof {
        link(b.put,take);
        reveal(linked);
        visible(seq![b.put,take],0,1);
        ThreadView::contains_trans(take.end,b.put.start,b.initialized);
    }
    let perm=Tracked(b.payload);
    box_extract!(p,consume(p,perm)).unwrap()
}

// Reuse of a cell joins the free-mask, ticket and pointer modification
// orders. An immediate second take cannot obtain any pointer.
fn transfer<T>(p:*mut T,Tracked(b):Tracked<RawBox<T>>,
    Ghost(old):Ghost<Rmw<*mut T>>,Ghost(put):Ghost<Rmw<*mut T>>,
    Ghost(take):Ghost<Rmw<*mut T>>,Ghost(duplicate):Ghost<Rmw<*mut T>>,
    Ghost(mask):Ghost<Seq<Rmw<u8>>>,Ghost(fifo):Ghost<Seq<Rmw<u64>>>,
    Ghost(initialized):Ghost<ThreadView>)->(out:T)
    requires allocated(put.next,&b),valid(old),valid(put),valid(take),valid(duplicate),
        adjacent(old,put),adjacent(put,take),adjacent(take,duplicate),p==take.previous,
        old.next==ptr_null_mut::<T>(),take.next==ptr_null_mut::<T>(),
        put.order==exchange(),take.order==exchange(),put.start.contains(initialized),
        chain(mask,0,mask.len()-1),mask.len()>1,
        mask[0].order==recycle_order(),mask.last().order==reserve_order(),
        mask[0].start.contains(old.end),put.start.contains(mask.last().end),
        chain(fifo,0,fifo.len()-1),fifo.len()>1,
        fifo[0].order==commit(),fifo.last().order==commit(),
        fifo[0].start.contains(put.end),take.start.contains(fifo.last().end),
    ensures out==b.body.value(),take.end.contains(initialized),
        take.start.contains(put.end),put.start.contains(old.end),
        duplicate.previous==ptr_null_mut::<T>(),duplicate.previous!=p,
{
    proof {
        reuse(old,put,take,mask,0,mask.len()-1,fifo,0,fifo.len()-1,ptr_null_mut::<T>(),initialized);
        link(take,duplicate);
    }
    let tracked stored=publish(b,put,initialized);
    claim(p,Tracked(stored),Ghost(take))
}
}
