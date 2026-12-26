// SC witness for the two destructive pointer exchanges in a queue slot.
include!("box_queue.rs");
use vstd::atomic::PAtomicPtr;
use vstd::raw_ptr::{allocate, deallocate, ptr_mut_write, ptr_mut_read, PointsTo};
use vstd::layout::layout_for_type_is_valid;
verus! {
fn transfer<T>(value:T, bits:u8) -> (out:T)
    requires 0 < bits < 128, vstd::layout::size_of::<T>() > 0,
    ensures out == value,
{
    layout_for_type_is_valid::<T>();
    let size = core::mem::size_of::<T>();
    let align = core::mem::align_of::<T>();
    let (raw, Tracked(region), Tracked(free)) = allocate(size, align);
    let tracked mut owned = region.into_typed::<T>(raw.addr());
    let ptr = raw as *mut T;
    ptr_mut_write(ptr, Tracked(&mut owned), value);
    let claimed = retrieve(ptr, bits, Tracked(&owned));
    let result = ptr_mut_read(claimed, Tracked(&mut owned));
    let tracked bytes = owned.into_raw();
    deallocate(claimed as *mut u8, size, align, Tracked(bytes), Tracked(free));
    result
}

// The exchange itself needs no assumption on the size of the payload.
// The initialized permission also prevents a null pointer from qualifying.
fn retrieve<T>(ptr:*mut T, bits:u8, Tracked(owned):Tracked<&PointsTo<T>>)
    -> (out:*mut T)
    requires 0 < bits < 128, owned.ptr() == ptr, owned.is_init(),
    ensures out == ptr, out.addr() != 0,
{
    proof { owned.is_nonnull(); }
    let empty = core::ptr::null_mut::<T>();
    let (cell, Tracked(mut slot)) = PAtomicPtr::new(empty);
    proof { selection(bits); }
    let (index, remaining) = select(bits);
    let before = cell.swap(Tracked(&mut slot), ptr);
    assert(before == empty);
    let ticket = append([0u8;8], index);
    assert(contents(ticket)[0] == index);
    assert(contents(ticket)[0] == ticket@[0]);
    let drained = remove(ticket);
    assert(ticket[0] == index && drained[7] == 0);
    let claimed = cell.swap(Tracked(&mut slot), empty);
    assert(claimed == ptr);
    let duplicate = cell.swap(Tracked(&mut slot), empty);
    assert(duplicate == empty);
    let returned = remaining | released(ticket[0]);
    assert(returned == bits);
    claimed
}
}
