// Couple the exact outstanding scan to the admission reservation.
// The input frame is the post-retirement batch under exclusive ownership.
include!("ring_budget.rs");
mod observed {
    include!("retirement_wait.rs");

include!("../src/io/race_steps.rs");
macro_rules! monitor_race {
    (fn resolve<T,E>($v:ident:Option<T>,$end:ident:bool,$e:ident:E)->Option<Result<T,E>> $body:block) => {
        verus! {
            fn resolve<T,E>($v:Option<T>,$end:bool,$e:E)->(out:Option<Result<T,E>>)
                ensures out==match $v {
                    Some(value)=>Some(Ok(value)),
                    None=>if $end {Some(Err($e))} else {None},
                },
            $body
        }
    };
}
race_steps!(monitor_race);

verus! {
// A suspended reaper cannot change the status between these polls.
// Expiry disposes a callback, never the storage behind the monitor.
pub(super) fn deadlines<T>(slots:&[Option<T>],calls:usize,terminal:bool)->(n:usize)
    requires exists|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some(),
    ensures n>0,
{
    let pending=outstanding(slots);
    assert(pending>0);
    let mut head=None;
    let mut q=BTreeMap::<u128,Option<PPtr<usize>>>::new();
    let mut next=0u128;
    assert(fresh(members(head,q@),next));
    let mut first=enroll_monitor(&mut head,&mut q,&mut next);
    let (peer,Tracked(right))=PPtr::new(calls);
    let old_peer=refresh_event(&mut head,&mut q,&mut first,Some(peer));
    assert(old_peer==Ok::<Option<PPtr<usize>>,Option<PPtr<usize>>>(None));
    let ghost kept=Map::<u128,Option<PPtr<usize>>>::empty().insert(first,Some(peer));
    let mut i=0usize;
    while i<calls
        invariant i<=calls,next==i+1,first==0,pending>0,btree_map_wf(&q),fifo(head,q@),
            kept==Map::<u128,Option<PPtr<usize>>>::empty().insert(first,Some(peer)),
            members(head,q@)==kept,
        decreases calls-i,
    {
        assert(fresh(members(head,q@),next));
        let id=enroll_monitor(&mut head,&mut q,&mut next);
        let mut key=pending_report(pending,id).unwrap();
        let (observer,Tracked(permit))=PPtr::new(i);
        let prior=refresh_event(&mut head,&mut q,&mut key,Some(observer));
        assert(prior==Ok::<Option<PPtr<usize>>,Option<PPtr<usize>>>(None));
        let result=resolve(None::<usize>,true,i);
        assert(result==Some(Err::<usize,usize>(i)));
        let target=if cfg!(cancel_peer_control) {first} else {key};
        let removed=cancel_event(&mut head,&mut q,target).unwrap().unwrap();
        assert(members(head,q@).contains_key(first));
        let label=removed.into_inner(Tracked(permit));
        assert(label==i);
        assert(members(head,q@) =~= kept);
        i+=1;
    }
    let original=if terminal {
        let (mut h,mut t)=detach_event(&mut head,&mut q);
        let stale=cancel_event(&mut head,&mut q,first);
        assert(stale.is_none());
        let (id,callback)=select_event(&mut h,&mut t).unwrap();
        assert(id==first);
        callback.unwrap()
    } else {
        // Without retirement the peer may independently leave.
        cancel_event(&mut head,&mut q,first).unwrap().unwrap()
    };
    let tag=original.into_inner(Tracked(right));
    assert(tag==calls);
    pending
}
}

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

verus! {
// The owner has already exited. Recheck the live reservation after
// arbitrarily many caller deadlines, then accept another status.
fn suspended_deadlines<T>(capacity:usize,depth:usize,live:&[Option<T>],
    later:&[Option<T>],calls:usize)->(out:(usize,Option<usize>))
    requires 0<depth<=capacity,live.len()<=depth,observed::subset(live@,later@),
        exists|j:int|0<=j<live.len() && (#[trigger] live@[j]).is_some(),
    ensures out.0+held(out.1)==capacity,
        out.1.is_none() <==> forall|j:int|0<=j<later.len() ==> (#[trigger] later@[j]).is_none(),
{
    let mut free=capacity-depth;
    let mut charge=Some(depth);
    let after=observed::count(later);
    let n=observed::deadlines(live,calls,after==0);
    let report=if cfg!(timeout_refund_control) && calls>0 {0} else {n};
    settle(&mut free,&mut charge,true,report,Ghost(0));
    assert(charge==Some(depth));
    batch(&mut free,&mut charge,true,later,Ghost(0));
    (free,charge)
}
}
