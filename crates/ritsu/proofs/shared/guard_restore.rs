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
