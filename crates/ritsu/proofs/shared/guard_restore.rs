#[path = "../../src/sync/guard_steps.rs"]
mod guard_steps;
use guard_steps::{edit_slot, restore_guard, take_slot, view_slot};

verus! {
fn exchange_value<T>(slot:&mut T,mut new:T)->(out:T)
    ensures *final(slot)==new,out==*old(slot),
{
    std::mem::swap(slot,&mut new);
    new
}
}

verus! {
// The borrowed guard is empty when its destructor is skipped. Restore
// consumes the owned value before the caller receives the permit back.
fn transfer_and_return<P,T>(slot:&mut Option<T>,permit:&mut Option<P>,value:&mut Option<T>)
    ->(credit:P)
    requires old(slot).is_none(),old(permit).is_some(),old(value).is_some(),
    ensures final(permit).is_none(), final(value).is_none(),
        *final(slot)==*old(value), Some(credit)==*old(permit),
{
    let (owned,mut payload)=guard_steps::transfer_writer(permit,value);
    assert(permit.is_none() && value.is_none());
    restore_guard(slot,&mut payload);
    assert(payload.is_none() && slot.is_some());
    owned.unwrap()
}

fn transfer_borrowed<T>(value:&mut Option<T>)->(owned:Option<T>)
    requires old(value).is_some(),
    ensures final(value).is_none(), owned==*old(value), owned.is_some(),
{
    lock_steps::withdraw(value)
}
}
