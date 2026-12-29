// Two registered retirement listeners and a final zero-slot report.
// A true callback result represents a contained panic.
include!("retirement_wait.rs");
mod capacity { include!("ring_budget.rs"); }
use capacity::{held,settle};

verus! {
// Interpret a suffix of status updates starting at any prior counter, including MAX.
spec fn recorded(n: u64, seen: bool, updates: Seq<Option<bool>>) -> (int, bool) {
    let count = n + updates.filter(|s: Option<bool>| s.is_some()).len();
    (if count > u64::MAX { u64::MAX as int } else { count },
        seen || updates.contains(Some(true)))
}

fn scan_history(n: u64, seen: bool, updates: &[Option<bool>]) -> (out: (u64, bool))
    ensures (out.0 as int, out.1) == recorded(n, seen, updates@),
{
    let mut state = (n, seen);
    let mut i = 0usize;
    while i < updates.len()
        invariant i <= updates.len(),
            (state.0 as int, state.1) == recorded(n, seen, updates@.take(i as int)),
        decreases updates.len() - i,
    {
        state = scan_steps::next_scan(state.0, state.1, updates[i]);
        proof {
            let prefix = updates@.take(i as int);
            assert(updates@.take(i + 1) =~= prefix.push(updates@[i as int]));
            prefix.lemma_filter_len_push(|s: Option<bool>| s.is_some(), updates@[i as int]);
            vstd::seq_lib::lemma_seq_contains_after_push(prefix, updates@[i as int], Some(true));
        }
        i += 1;
    }
    assert(updates@.take(i as int) =~= updates@);
    state
}

fn deliver_pair<T,W,F:Fn(W,usize)->bool>(slots:&[Option<T>],a:W,b:W,invoke:F)
    ->(out:(bool,bool))
    requires forall|i:int|0<=i<slots.len() ==> (#[trigger] slots@[i]).is_none(),
        forall|w:W| #[trigger] invoke.requires((w,0usize)),
    ensures invoke.ensures((a,0usize),out.0),invoke.ensures((b,0usize),out.1),
{
    let mut head=None;
    let mut q=BTreeMap::<u128,Option<PPtr<W>>>::new();
    let mut next=0u128;
    let (first,Tracked(pa))=PPtr::new(a);
    let (second,Tracked(pb))=PPtr::new(b);
    assert(fresh(members(head,q@),next));
    let mut x=enroll_monitor(&mut head,&mut q,&mut next);
    let mut y=enroll_monitor(&mut head,&mut q,&mut next);
    let prior=refresh_event(&mut head,&mut q,&mut x,Some(first));
    assert(prior.is_ok());
    let other=refresh_event(&mut head,&mut q,&mut y,Some(second));
    assert(other.is_ok());
    assert(members(head,q@) =~= Map::<u128,Option<PPtr<W>>>::empty()
        .insert(x,Some(first)).insert(y,Some(second)));
    let status=outstanding(slots);
    assert(status==0);
    let skip=empty_event(&head,&q);
    assert(!skip);
    let (mut h,mut t)=detach_event(&mut head,&mut q);
    let (id,p)=select_event(&mut h,&mut t).unwrap();
    assert(id==x);
    let failed=invoke(p.unwrap().into_inner(Tracked(pa)),status);
    // A listener dropped after detach cannot withdraw the second call.
    let stale=cancel_event(&mut head,&mut q,y);
    assert(stale.is_none());
    let retry=pending_report(status,y);
    assert(retry.is_none());
    if cfg!(stop_on_fault_control) && failed {
        return (failed,false);
    }
    let (key,r)=select_event(&mut h,&mut t).unwrap();
    assert(key==y);
    let fault=invoke(r.unwrap().into_inner(Tracked(pb)),status);
    assert(members(h,t@) =~= Map::<u128,Option<PPtr<W>>>::empty());
    let exhausted=empty_event(&h,&t);
    assert(exhausted);
    (failed,fault)
}
}

verus! {
// A detached batch can include unpolled tickets and isolated callback faults.
// The ghost map records the result at each original identity, including None.
fn deliver_batch<W,F:Fn(W,usize)->bool>(mut h:Head<Option<W>>,mut t:Tail<Option<W>>,invoke:F)
    ->(receipts:Ghost<Map<u128,Option<bool>>>)
    requires btree_map_wf(&t),fifo(h,t@),
        forall|w:W| #[trigger] invoke.requires((w,0usize)),
    ensures receipts@.dom()==members(h,t@).dom(),
        forall|id:u128| #[trigger] receipts@.contains_key(id) ==> (
            match members(h,t@)[id] {
                None=>receipts@[id].is_none(),
                Some(w)=>receipts@[id].is_some() && invoke.ensures((w,0usize),receipts@[id].unwrap()),
            }),
    decreases members(h,t@).dom().len(),
{
    let ghost before=members(h,t@);
    match select_event(&mut h,&mut t) {
        None=>Ghost(Map::empty()),
        Some((id,slot))=>{
            let ghost remaining=members(h,t@);
            assert(remaining.dom() =~= before.dom().remove(id));
            let result=match slot {
                None=>None,
                Some(w)=>Some(invoke(w,0usize)),
            };
            if cfg!(discard_tail_control) && result==Some(true) {
                return Ghost(Map::empty().insert(id,result));
            }
            let Ghost(rest)=deliver_batch(h,t,invoke);
            assert(!rest.contains_key(id));
            let ghost all=rest.insert(id,result);
            assert(all.dom() =~= before.dom());
            assert forall|k:u128| #[trigger] all.contains_key(k) implies (
                match before[k] {
                    None=>all[k].is_none(),
                    Some(w)=>all[k].is_some() && invoke.ensures((w,0usize),all[k].unwrap()),
                }) by {
                if k!=id {
                    assert(rest.contains_key(k));
                    assert(remaining[k]==before[k]);
                }
            }
            Ghost(all)
        },
    }
}
}

verus! {
// Scan the live slot image before transferring any listener. The live queue
// is untouched while there is debt. A zero image transfers every ticket.
fn scan_delivery<T,W,F:Fn(W,usize)->bool>(
    free:&mut usize,charge:&mut Option<usize>,exited:bool,Ghost(other):Ghost<nat>,
    slots:&[Option<T>],head:&mut Head<Option<W>>,q:&mut Tail<Option<W>>,invoke:F)
    ->(out:(usize,Ghost<Map<u128,Option<bool>>>))
    requires btree_map_wf(old(q)),fifo(*old(head),old(q)@),
        *old(free)+held(*old(charge))+other<=usize::MAX,
        forall|w:W| #[trigger] invoke.requires((w,0usize)),
    ensures btree_map_wf(final(q)),fifo(*final(head),final(q)@),
        *final(free)+held(*final(charge))+other==*old(free)+held(*old(charge))+other,
        if exited && out.0==0 { final(charge).is_none() }
        else { *final(charge)==*old(charge) && *final(free)==*old(free) },
        out.0==remaining(slots@,slots@.len()),
        out.0==0 <==> forall|k:int|0<=k<slots.len() ==> (#[trigger] slots@[k]).is_none(),
        ({
            let initial=members(*old(head),old(q)@);
            let live=members(*final(head),final(q)@);
            let calls=out.1@;
            if out.0>0 {
                live==initial && calls==Map::<u128,Option<bool>>::empty()
            } else {
                &&& live==Map::<u128,Option<W>>::empty()
                &&& calls.dom()==initial.dom()
                &&& forall|id:u128| #[trigger] calls.contains_key(id) ==> (
                    match initial[id] {
                        None=>calls[id].is_none(),
                        Some(w)=>calls[id].is_some() && invoke.ensures((w,0usize),calls[id].unwrap()),
                    })
            }
        }),
{
    let count=outstanding(slots);
    let release=exited || cfg!(notify_implies_exit_control);
    settle(free,charge,release,count,Ghost(other));
    assert(exited || *charge==*old(charge));
    if count>0 && !cfg!(premature_delivery_control) {
        return (count,Ghost(Map::empty()));
    }
    let (h,t)=detach_event(head,q);
    let calls=deliver_batch(h,t,invoke);
    (count,calls)
}
}

// A polled ticket carries (requested slots, setup fails, exit observed).
// The old charge is consumed once even if exit occurs between callbacks.
verus! {
fn replace_from_batch(mut h:Head<Option<(usize,bool,bool)>>,
    mut t:Tail<Option<(usize,bool,bool)>>,free:&mut usize,old_ring:&mut Option<usize>,
    exited:bool,Ghost(other):Ghost<nat>) ->(kept:usize)
    requires btree_map_wf(&t),fifo(h,t@),
        *old(free)+held(*old(old_ring))+other<=usize::MAX,
    ensures final(old_ring).is_none(),
        !exited && (forall|k:u128| #[trigger] members(h,t@).contains_key(k)
            ==> (members(h,t@)[k].is_some() ==> !members(h,t@)[k].unwrap().2))
            ==> kept<=*old(free),
        *final(free)+kept==*old(free)+held(*old(old_ring)),
    decreases members(h,t@).dom().len(),
{
    let ghost before=members(h,t@);
    match select_event(&mut h,&mut t) {
        None=>{
            settle(free,old_ring,true,0,Ghost(other));
            0
        },
        Some((id,slot))=>{
            assert(members(h,t@).dom() =~= before.dom().remove(id));
            let mut seen=exited;
            let mut retained=0usize;
            if let Some((n,failed,observed))=slot {
                seen=seen || observed;
                settle(free,old_ring,seen || cfg!(early_reopen_control),0,Ghost(other));
                let prior=*free;
                if n<=256 && capacity::take_slots(free,n) {
                    if failed {
                        if !cfg!(omit_setup_refund_control) {
                            capacity::refund_slots(free,n);
                        }
                        assert(*free==prior);
                    } else {
                        retained=n;
                    }
                }
            }
            proof { if !exited && (forall|k:u128| #[trigger] before.contains_key(k)
                    ==> (before[k].is_some() ==> !before[k].unwrap().2)) {
                assert(!seen);
                assert(*free+retained==*old(free));
                assert forall|k:u128| #[trigger] members(h,t@).contains_key(k)
                    implies (members(h,t@)[k].is_some() ==> !members(h,t@)[k].unwrap().2) by {
                    assert(before.contains_key(k));
                }
            } }
            let rest=replace_from_batch(h,t,free,old_ring,seen,Ghost(other+retained as nat));
            retained+rest
        },
    }
}
}

verus! {
// Compose a concrete outstanding scan with queue transfer and the
// replacement history. The terminal case includes eventual exit.
fn scan_replacements<T>(slots:&[Option<T>],h:&mut Head<Option<(usize,bool,bool)>>,
    t:&mut Tail<Option<(usize,bool,bool)>>,free:&mut usize,charge:&mut Option<usize>,
    exited:bool,Ghost(other):Ghost<nat>)->(out:(usize,usize))
    requires btree_map_wf(old(t)),fifo(*old(h),old(t)@),
        *old(free)+held(*old(charge))+other<=usize::MAX,
    ensures btree_map_wf(final(t)),fifo(*final(h),final(t)@),
        out.0==remaining(slots@,slots@.len()),
        out.0==0 <==> forall|i:int| 0<=i<slots.len() ==> (#[trigger] slots@[i]).is_none(),
        *final(free)+held(*final(charge))+out.1==*old(free)+held(*old(charge)),
        if out.0>0 {
            &&& members(*final(h),final(t)@)==members(*old(h),old(t)@)
            &&& *final(charge)==*old(charge)
            &&& out.1==0
        } else {
            &&& members(*final(h),final(t)@).dom().is_empty()
            &&& final(charge).is_none()
        },
        !exited && (forall|k:u128| #[trigger] members(*old(h),old(t)@).contains_key(k)
            ==> (members(*old(h),old(t)@)[k].is_some()
                ==> !members(*old(h),old(t)@)[k].unwrap().2)) ==> out.1<=*old(free),
{
    let count=outstanding(slots);
    settle(free,charge,exited,count,Ghost(other));
    if count!=0 {return (count,0);}
    let (head,tail)=detach_event(h,t);
    let seen=exited;
    let retained=replace_from_batch(head,tail,free,charge,seen,Ghost(other));
    (count,retained)
}
}
