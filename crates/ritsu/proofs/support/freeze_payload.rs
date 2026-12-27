verus! {
// Retain the initialized payload and its deallocation right together.
fn freeze<T>(v:T)->(r:FlightRight<T>)
    requires size_of::<T>()>0,
    ensures holds(r,v),
{
    layout_for_type_is_valid::<T>();
    let (raw,Tracked(region),Tracked(free))=allocate(core::mem::size_of::<T>(),core::mem::align_of::<T>());
    let tracked mut mem=region.into_typed::<T>(raw.addr());
    let data=raw as *mut T;
    ptr_mut_write(data,Tracked(&mut mem),v);
    FlightRight{data,bytes:Tracked(mem),free:Tracked(free)}
}
}
