// Couple the exact outstanding scan to the admission reservation.
// The input frame is the post-retirement batch under exclusive ownership.
include!("ring_budget.rs");
mod observed {
    include!("retirement_wait.rs");
    verus! {
    pub(super) open spec fn subset<T>(prev:Seq<Option<T>>,now:Seq<Option<T>>)->bool {
        prev.len()==now.len() && forall|i:int|0<=i<now.len() && (#[trigger] now[i]).is_some()
            ==> prev[i]==now[i]
    }

    proof fn shrinks<T>(prev:Seq<Option<T>>,now:Seq<Option<T>>,end:nat)
        requires subset(prev,now),end<=now.len(),
        ensures remaining(now,end)<=remaining(prev,end),
        decreases end,
    {
        if end>0 {
            shrinks(prev,now,(end-1) as nat);
            assert(now[end-1].is_some() ==> prev[end-1]==now[end-1]);
        }
    }

    pub(super) fn pair<T>(prev:&[Option<T>],now:&[Option<T>])->(out:(usize,usize))
        requires subset(prev@,now@),
        ensures out.1<=out.0,
            out.0==0 <==> forall|i:int|0<=i<prev.len() ==> (#[trigger] prev@[i]).is_none(),
            out.1==0 <==> forall|i:int|0<=i<now.len() ==> (#[trigger] now@[i]).is_none(),
    {
        proof { shrinks(prev@,now@,now@.len()); }
        (outstanding(prev),outstanding(now))
    }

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

verus! {
// Replay two production scans around an arbitrary retirement interval.
// Re-applying the first status at exit must not release a live charge.
fn rescan<T>(capacity:usize,depth:usize,prev:&[Option<T>],now:&[Option<T>],
    earlier_exit:bool,exit_between:bool)->(out:(usize,Option<usize>))
    requires 0<depth<=capacity,prev.len()<=depth,observed::subset(prev@,now@),
    ensures out.0+held(out.1)==capacity,
        out.1.is_none() <==> (earlier_exit || exit_between) &&
            (forall|i:int|0<=i<now.len() ==> (#[trigger] now@[i]).is_none()),
{
    let mut charge=Some(depth);
    let mut free=capacity-depth;
    let (before,after)=observed::pair(prev,now);
    settle(&mut free,&mut charge,earlier_exit,before,Ghost(0));
    let exited=earlier_exit || exit_between;
    settle(&mut free,&mut charge,exited,before,Ghost(0));
    let report=if cfg!(old_scan_control) {before} else {after};
    settle(&mut free,&mut charge,exited,report,Ghost(0));
    assert(charge.is_none()==(exited && after==0));
    (free,charge)
}
}
