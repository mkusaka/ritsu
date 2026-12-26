use vstd::raw_ptr::{allocate, deallocate, ptr_mut_write, ptr_mut_read, PointsTo, Dealloc};
use vstd::layout::{layout_for_type_is_valid, size_of, align_of};
verus! {
struct FlightRight<T> {
    data: *mut T,
    bytes: Tracked<PointsTo<T>>,
    free: Tracked<Dealloc>,
}

spec fn holds<T>(r:FlightRight<T>, v:T)->bool {
    &&& r.bytes@.ptr() == r.data
    &&& r.bytes@.is_init()
    &&& r.bytes@.value() == v
    &&& r.free@.addr() == r.data.addr()
    &&& r.free@.provenance() == r.data@.provenance
    &&& r.free@.size() == size_of::<T>()
    &&& r.free@.align() == align_of::<T>()
}

// A release consumes exactly the rights returned by the completion cut.
// The caller must first own a terminal completion or an unentered tail.
fn release_payload<T>(r:FlightRight<T>,Ghost(v):Ghost<T>)->(out:T)
    requires holds(r,v), size_of::<T>()>0,
    ensures out==v,
{
    let FlightRight{data,bytes:Tracked(mut payload),free:Tracked(free)}=r;
    let value=ptr_mut_read(data,Tracked(&mut payload));
    let tracked raw=payload.into_raw();
    deallocate(data as *mut u8,core::mem::size_of::<T>(),core::mem::align_of::<T>(),Tracked(raw),Tracked(free));
    value
}

fn allocate_payload<T>(v:T)->(right:FlightRight<T>)
    requires size_of::<T>()>0,
    ensures holds(right,v),
{
    layout_for_type_is_valid::<T>();
    let (raw,Tracked(region),Tracked(free))=allocate(core::mem::size_of::<T>(),core::mem::align_of::<T>());
    let tracked mut mem=region.into_typed::<T>(raw.addr());
    let data=raw as *mut T;
    ptr_mut_write(data,Tracked(&mut mem),v);
    let right=FlightRight{data,bytes:Tracked(mem),free:Tracked(free)};
    assert(holds(right,v));
    right
}
}
