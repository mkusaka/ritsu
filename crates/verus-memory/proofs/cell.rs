// SC witness for the two destructive pointer exchanges in a queue slot.
include!("box_queue.rs");
use vstd::atomic::PAtomicPtr;
include!("support/raw_box.rs");
include!("../src/box_extract.rs");
verus! {
fn transfer<T>(value:T, bits:u8) -> (out:T)
    requires 0 < bits < 128,
    ensures out == value,
{
    let (ptr,Tracked(owned))=pack(value);
    let claimed=retrieve(ptr,bits,Tracked(&owned.body));
    let perm=Tracked(owned);
    box_extract!(claimed,consume(claimed,perm)).unwrap()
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
    let grant=Tracked(&mut slot);
    let (before,vacant)=box_install!(box_swap!(put cell,ptr,sc grant));
    assert(vacant);
    assert(before == empty);
    let ticket = append([0u8;8], index);
    assert(contents(ticket)[0] == index);
    assert(contents(ticket)[0] == ticket@[0]);
    let drained = remove(ticket);
    assert(ticket[0] == index && drained[7] == 0);
    let claimed = box_swap!(take cell,T,sc verus_exec_expr!(Tracked(&mut slot)));
    assert(claimed == ptr);
    let duplicate = box_swap!(take cell,T,sc verus_exec_expr!(Tracked(&mut slot)));
    assert(duplicate == empty);
    let next=box_extract!(duplicate,duplicate);
    assert(next.is_none());
    let returned = remaining | released(ticket[0]);
    assert(returned == bits);
    claimed
}
}
