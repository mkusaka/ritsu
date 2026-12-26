// Shared by the executable SC swap and the iRC11 swap relation.
// A zero-sized payload owns initialized data without an allocator receipt.
use vstd::raw_ptr::{allocate,deallocate,ptr_mut_write,ptr_mut_read,PointsTo,PointsToRaw,Dealloc};
use vstd::layout::{layout_for_type_is_valid,size_of,align_of};

verus! {
tracked struct RawBox<T> {
    tracked body:PointsTo<T>,
    tracked free:Option<Dealloc>,
}
spec fn allocated<T>(p:*mut T,b:&RawBox<T>)->bool {
    &&& p.addr()!=0
    &&& b.body.ptr()==p && b.body.is_init()
    &&& if size_of::<T>()==0 { b.free.is_none() } else {
        b.free.is_some() && b.free.unwrap().addr()==p.addr() &&
        b.free.unwrap().provenance()==p@.provenance &&
        b.free.unwrap().size()==size_of::<T>() && b.free.unwrap().align()==align_of::<T>()
    }
}
fn pack<T>(v:T)->(out:(*mut T,Tracked<RawBox<T>>))
    ensures allocated(out.0,&out.1@),out.1@.body.value()==v,
{
    layout_for_type_is_valid::<T>();
    let size=core::mem::size_of::<T>();
    let align=core::mem::align_of::<T>();
    if size==0 {
        let p=core::ptr::null_mut::<T>().with_addr(align);
        let tracked region=PointsToRaw::empty(p@.provenance);
        assert(region.is_range(align as int,0));
        let tracked mut body=region.into_typed::<T>(align);
        ptr_mut_write(p,Tracked(&mut body),v);
        (p,Tracked(RawBox{body,free:None}))
    } else {
        let (raw,Tracked(region),Tracked(free))=allocate(size,align);
        let tracked mut body=region.into_typed::<T>(raw.addr());
        let p=raw as *mut T;
        ptr_mut_write(p,Tracked(&mut body),v);
        proof {body.is_nonnull();}
        (p,Tracked(RawBox{body,free:Some(free)}))
    }
}
fn consume<T>(p:*mut T,Tracked(b):Tracked<RawBox<T>>)->(out:T)
    requires allocated(p,&b),
    ensures out==b.body.value(),
{
    let tracked mut body=b.body;
    let value=ptr_mut_read(p,Tracked(&mut body));
    let size=core::mem::size_of::<T>();
    if size!=0 {
        let align=core::mem::align_of::<T>();
        let tracked region=body.into_raw();
        let tracked free=b.free.tracked_unwrap();
        deallocate(p as *mut u8,size,align,Tracked(region),Tracked(free));
    }
    value
}
}
