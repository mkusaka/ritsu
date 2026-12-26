// Couple the exact outstanding scan to the admission reservation.
// The input frame is the post-retirement batch under exclusive ownership.
include!("ring_budget.rs");
mod observed {
    include!("retirement_wait.rs");
    verus! {
    pub(super) fn count<T>(slots:&[Option<T>])->(n:usize)
        ensures n==0 <==> forall|j:int|0<=j<slots.len() ==> (#[trigger] slots@[j]).is_none(),
    {
        outstanding(slots)
    }
    }
}

verus! {
fn batch<T>(free:&mut usize,charge:&mut Option<usize>,exited:bool,
    slots:&[Option<T>],Ghost(other):Ghost<nat>)
    requires *old(free)+held(*old(charge))+other<=usize::MAX,
    ensures *final(free)+held(*final(charge))+other==*old(free)+held(*old(charge))+other,
        if exited && (forall|j:int|0<=j<slots.len() ==> (#[trigger] slots@[j]).is_none()) {
            final(charge).is_none()
        } else {
            *final(charge)==*old(charge) && *final(free)==*old(free)
        },
{
    let pending=observed::count(slots);
    let n=if cfg!(ignore_live_control) {0} else {pending};
    settle(free,charge,exited,n,Ghost(other));
}
}
