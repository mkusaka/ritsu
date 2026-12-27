// Check the exact acquisition, cancellation and direct handoff bodies.
include!("grant.rs");
include!("../src/primitives/mutex_steps.rs");
use vstd::simple_pptr::PPtr;

verus! {
spec fn selected<W>(before:Map<u128,W>,after:Map<u128,W>,out:Option<(u128,W)>) -> bool {
    match out {
        None => before==Map::<u128,W>::empty() && after==before,
        Some((id,w)) => before.contains_key(id) && before[id]==w
            && after==before.remove(id)
            && forall|j:u128| #[trigger] before.contains_key(j) ==> id<=j,
    }
}
spec fn pending<W>(q:Map<u128,W>,ticket:Option<u128>) -> bool {
    ticket.is_some() && q.contains_key(ticket.unwrap())
}
}

macro_rules! checked_mutex {
    (fn take_unreserved<T>($v:ident:&mut Option<T>, $busy:ident:bool)->Option<T> $try:block
     fn select_lock<W>($m:ident:&mut BTreeMap<u128,W>, $b:ident:&mut bool)->Option<(u128,W)> $select:block
     fn claim_mutex<'a,T,W>($d:ident:&mut Option<T>, $f:ident:&mut bool, $c:ident:&'a BTreeMap<u128,W>,
         $z:ident:&mut Option<u128>)->(Option<T>,Option<&'a W>) $claim:block
     fn poll_lock<T,W>($s:ident:&mut Option<T>, $r:ident:&mut bool, $q:ident:&mut BTreeMap<u128,W>,
        $n:ident:&mut u128, $t:ident:&mut Option<u128>, $w:ident:W)->(Option<T>,Option<W>) $poll:block
     fn cancel_lock<W>($a:ident:&mut BTreeMap<u128,W>, $h:ident:&mut bool,
        $x:ident:&mut Option<u128>)->(Option<W>,Option<(u128,W)>) $cancel:block) => {
        verus! {
            fn take_unreserved<T>($v:&mut Option<T>, $busy:bool)->(out:Option<T>)
                ensures if $busy {out.is_none() && *final($v)==*old($v)}
                    else {out==*old($v) && final($v).is_none()},
            $try
            fn select_lock<W>($m:&mut BTreeMap<u128,W>, $b:&mut bool)->(out:Option<(u128,W)>)
                requires btree_map_wf(old($m)),
                ensures btree_map_wf(final($m)), selected(old($m)@,final($m)@,out),
                    *final($b)==out.is_some(),
            $select

            fn claim_mutex<'a,T,W>($d:&mut Option<T>, $f:&mut bool, $c:&'a BTreeMap<u128,W>,
                 $z:&mut Option<u128>)->(out:(Option<T>,Option<&'a W>))
                requires btree_map_wf($c), *old($f) ==> old($d).is_some(),
                ensures if pending($c@,*old($z)) {
                    out.1.is_some() && *out.1.unwrap()==$c@[old($z).unwrap()]
                } else {out.1.is_none()},
                if *old($f) && old($z).is_some() && !pending($c@,*old($z)) {
                    out.0==*old($d) && out.0.is_some() && final($d).is_none() && !*final($f) && final($z).is_none()
                } else {
                    out.0.is_none() && *final($d)==*old($d) && *final($f)==*old($f) && *final($z)==*old($z)
                },
            $claim

            fn poll_lock<T,W>($s:&mut Option<T>, $r:&mut bool, $q:&mut BTreeMap<u128,W>,
                $n:&mut u128, $t:&mut Option<u128>, $w:W)->(out:(Option<T>,Option<W>))
                requires btree_map_wf(old($q)), fresh(old($q)@,*old($n)), *old($n)<u128::MAX || old($t).is_some() || (old($s).is_some() && !*old($r)),
                    *old($r) ==> old($s).is_some(),
                    old($t).is_some() && !pending(old($q)@,*old($t)) ==> *old($r),
                ensures btree_map_wf(final($q)), fresh(final($q)@,*final($n)),
                    out.0.is_some() == final($t).is_none(),
                    if pending(old($q)@,*old($t)) {
                        let id=old($t).unwrap();
                        out==(None::<T>,Some(old($q)@[id]))
                        && final($q)@==old($q)@.insert(id,$w)
                        && *final($n)==*old($n) && *final($t)==*old($t)
                        && *final($s)==*old($s) && *final($r)==*old($r)
                    } else if old($t).is_none() && (*old($r) || old($s).is_none()) {
                        out==(None::<T>,None::<W>)
                        && *final($t)==Some(*old($n)) && *final($n)==*old($n)+1
                        && final($q)@==old($q)@.insert(*old($n),$w)
                        && *final($s)==*old($s) && *final($r)==*old($r)
                    } else {
                        out==(*old($s),Some($w)) && out.0.is_some()
                        && *final($n)==*old($n) && final($q)@==old($q)@
                        && final($s).is_none() && !*final($r)
                    },
            $poll

            fn cancel_lock<W>($a:&mut BTreeMap<u128,W>, $h:&mut bool, $x:&mut Option<u128>)
                -> (out:(Option<W>,Option<(u128,W)>))
                requires btree_map_wf(old($a)),
                    old($x).is_some() && !pending(old($a)@,*old($x)) ==> *old($h),
                ensures btree_map_wf(final($a)), final($x).is_none(),
                    if old($x).is_none() {
                        out==(None::<W>,None::<(u128,W)>) && final($a)@==old($a)@
                        && *final($h)==*old($h)
                    } else if pending(old($a)@,*old($x)) {
                        let id=old($x).unwrap();
                        out==(Some(old($a)@[id]),None::<(u128,W)>)
                        && final($a)@==old($a)@.remove(id) && *final($h)==*old($h)
                    } else {
                        out.0.is_none() && selected(old($a)@.remove(old($x).unwrap()),final($a)@,out.1)
                        && *final($h)==out.1.is_some()
                    },
            $cancel
        }
    }
}
mutex_steps!(checked_mutex);

verus! {
// Live keys are the outstanding future rights. At most one such key is
// absent. Only that key can acquire or forward a reserved payload.
spec fn valid<W>(q:Map<u128,W>, live:Set<u128>, next:u128, stored:bool, reserved:bool) -> bool {
    &&& q.dom().subset_of(live)
    &&& selected_prefix(q,live)
    &&& forall|i:u128| #[trigger] live.contains(i) ==> i<next
    &&& if reserved {
        stored && exists|id:u128| #[trigger] live.contains(id) && !q.contains_key(id)
            && live==q.dom().insert(id)
    } else { live==q.dom() && (stored ==> live==Set::<u128>::empty()) }
}

spec fn rights(live:Set<u128>, prior:Option<u128>, after:Option<u128>) -> Set<u128> {
    let rest=match prior {Some(id)=>live.remove(id),None=>live};
    match after {Some(id)=>rest.insert(id),None=>rest}
}

proof fn selected_owner<W>(q:Map<u128,W>, live:Set<u128>, next:u128, stored:bool,
    reserved:bool, id:u128)
    requires valid(q,live,next,stored,reserved), live.contains(id),!q.contains_key(id),
    ensures reserved, stored, live.remove(id)==q.dom(),at_front(live,Some(id)),
{
    let key=choose|k:u128| #[trigger] live.contains(k) && !q.contains_key(k)
        && live==q.dom().insert(k);
    assert(key==id);
    assert(live.remove(id) =~= q.dom());
}

proof fn handoff<W>(before:Map<u128,W>, after:Map<u128,W>, out:Option<(u128,W)>, next:u128)
    requires fresh(before,next), selected(before,after,out),
    ensures valid(after,before.dom(),next,true,out.is_some()),
{
    if let Some((id,_))=out {
        assert(before.dom() =~= after.dom().insert(id));
        assert(before.dom().contains(id) && !after.contains_key(id));
    } else {
        assert(before.dom() =~= Set::<u128>::empty());
    }
}

fn observe<T,W>(slot:&mut Option<T>,reserved:&mut bool,q:&mut BTreeMap<u128,W>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,Ghost(live):Ghost<Set<u128>>)
    -> (out:(Option<T>,Option<W>))
    requires btree_map_wf(old(q)), valid(old(q)@,live,*old(next),old(slot).is_some(),*old(reserved)),
        *old(next)<u128::MAX || old(ticket).is_some() || (old(slot).is_some() && !*old(reserved)),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),
        valid(final(q)@,rights(live,*old(ticket),*final(ticket)),*final(next),
            final(slot).is_some(),*final(reserved)),
        out.0.is_some() ==> at_front(live,*old(ticket)),
        out.0.is_some() ==> out.0==*old(slot) && final(slot).is_none(),
        out.0.is_none() ==> *old(slot)==*final(slot),
        out.0.is_some()==final(ticket).is_none(),
        out.0.is_some() ==> final(q)@==old(q)@ && out.1==Some(wake) && *final(next)==*old(next),
        final(ticket).is_some() ==> ({
            let k=final(ticket).unwrap();
            &&& final(q)@==old(q)@.insert(k,wake)
            &&& if old(ticket).is_some() {
                *final(ticket)==*old(ticket) && *final(next)==*old(next) && out.1==Some(old(q)@[k])
            } else {k==*old(next) && *final(next)==*old(next)+1 && out.1.is_none()}
        }),
        old(ticket).is_some() ==> final(q)@.dom()==old(q)@.dom()
            && out.0.is_some()==!old(q)@.contains_key(old(ticket).unwrap()),
        old(ticket).is_none() ==> out.0.is_some()==(old(slot).is_some() && !*old(reserved)),
        old(ticket).is_none() ==> final(q)@.dom()==if out.0.is_some(){
            old(q)@.dom()
        } else {old(q)@.dom().insert(*old(next))},
{
    let prior=*ticket;
    proof {
        assert(fresh(q@,*next));
        if let Some(id)=prior {
            if !q@.contains_key(id) { selected_owner(q@,live,*next,slot.is_some(),*reserved,id); }
        }
    }
    let out=poll_lock(slot,reserved,q,next,ticket,wake);
    let ghost now=rights(live,prior,*ticket);
    proof {
        if pending(old(q)@,prior) {
            assert(now =~= live);
            assert(q@.dom() =~= old(q)@.dom());
        } else if ticket.is_some() {
            let id=ticket.unwrap();
            assert(q@.dom() =~= old(q)@.dom().insert(id));
            if *reserved {
                let ghost owner=choose|k:u128| #[trigger] live.contains(k) && !old(q)@.contains_key(k)
                    && live==old(q)@.dom().insert(k);
                assert(owner!=id);
                assert(now =~= q@.dom().insert(owner));
                assert(now.contains(owner) && !q@.contains_key(owner));
            }
        }
    }
    out
}

// Project the second locked check in Lock::contended. A fresh poll of
// a blocked lock must receive its place in FIFO order, even at zero
// budget. A free lock is left untouched for a later metered take.
fn metered_observe<T,W>(slot:&mut Option<T>,reserved:&mut bool,q:&mut BTreeMap<u128,W>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,empty:bool,Ghost(live):Ghost<Set<u128>>)
    -> (out:(Option<T>,Option<W>))
    requires btree_map_wf(old(q)),valid(old(q)@,live,*old(next),old(slot).is_some(),*old(reserved)),
        *old(next)<u128::MAX || old(ticket).is_some() || (old(slot).is_some() && !*old(reserved)),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),
        valid(final(q)@,rights(live,*old(ticket),*final(ticket)),*final(next),
            final(slot).is_some(),*final(reserved)),
        out.0.is_some() ==> out.0==*old(slot),
        if old(ticket).is_some() {
            out.0.is_some()==!old(q)@.contains_key(old(ticket).unwrap())
            && final(q)@.dom()==old(q)@.dom()
        } else if old(slot).is_none() || *old(reserved) {
            out.0.is_none() && *final(ticket)==Some(*old(next))
            && final(q)@.dom()==old(q)@.dom().insert(*old(next))
            && final(q)@==old(q)@.insert(*old(next),wake)
        } else if empty {
            out==(None::<T>,Some(wake)) && *final(ticket)==*old(ticket)
            && *final(slot)==*old(slot) && *final(reserved)==*old(reserved)
            && *final(next)==*old(next) && final(q)@==old(q)@
        } else { out.0==*old(slot) && final(slot).is_none() },
{
    let available=slot.is_some() && !*reserved;
    if ticket.is_none() && available && empty { return (None,Some(wake)); }
    observe(slot,reserved,q,next,ticket,wake,Ghost(live))
}

fn drop_future<W>(q:&mut BTreeMap<u128,W>,reserved:&mut bool,ticket:&mut Option<u128>,
    stored:bool,next:u128,Ghost(live):Ghost<Set<u128>>) -> (out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)), valid(old(q)@,live,next,stored,*old(reserved)),
        old(ticket).is_some(), live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),final(ticket).is_none(),
        valid(final(q)@,live.remove(old(ticket).unwrap()),next,stored,*final(reserved)),
        out.0.is_some()==old(q)@.contains_key(old(ticket).unwrap()),
        if out.0.is_some() {
            out.0==Some(old(q)@[old(ticket).unwrap()]) && final(q)@==old(q)@.remove(old(ticket).unwrap()) && out.1.is_none()
        } else {selected(old(q)@,final(q)@,out.1)},
{
    let id=ticket.unwrap();
    proof {
        if !q@.contains_key(id) { selected_owner(q@,live,next,stored,*reserved,id); }
    }
    let out=cancel_lock(q,reserved,ticket);
    proof {
        if !old(q)@.contains_key(id) {
            assert(old(q)@.remove(id) =~= old(q)@);
            assert(fresh(old(q)@,next));
            handoff(old(q)@,q@,out.1,next);
        } else if *reserved {
            let owner=choose|k:u128| #[trigger] live.contains(k) && !old(q)@.contains_key(k)
                && live==old(q)@.dom().insert(k);
            assert(live.remove(id) =~= q@.dom().insert(owner));
            assert(live.remove(id).contains(owner) && !q@.contains_key(owner));
        } else {
            assert(live.remove(id) =~= q@.dom());
        }
    }
    out
}
}

include!("../src/sync/lock_steps.rs");
macro_rules! restore_client {
    ($take:item fn restore<T>($slot:ident:&mut Option<T>,$value:ident:T) $put:block $exclusive:item) => {
        verus! {
            fn restore<T>($slot:&mut Option<T>,$value:T)
                requires old($slot).is_none(),
                ensures *final($slot)==Some($value),
            $put
        }
    }
}
lock_steps!(restore_client);
include!("shared/guard_restore.rs");

verus! {
fn return_owned_guard<T,W>(slot:&mut Option<T>,guard:&mut Option<T>,q:&mut BTreeMap<u128,W>,
    reserved:&mut bool,next:u128,Ghost(live):Ghost<Set<u128>>) -> (out:Option<(u128,W)>)
    requires old(guard).is_some(),old(slot).is_none(), btree_map_wf(old(q)), valid(old(q)@,live,next,false,*old(reserved)),
    ensures *final(slot)==*old(guard),final(guard).is_none(), btree_map_wf(final(q)),
        valid(final(q)@,live,next,true,*final(reserved)),
        selected(old(q)@,final(q)@,out),
{
    restore_guard(slot,guard);
    if q.is_empty() {
        assert(key_obeys_cmp_spec::<u128>());
        assert(q@ =~= Map::<u128,W>::empty());
        assert(q@.dom() =~= Set::<u128>::empty());
        return None;
    }
    let out=select_lock(q,reserved);
    proof {
        assert(fresh(old(q)@,next));
        handoff(old(q)@,q@,out,next);
    }
    out
}

fn return_guard<T,W>(slot:&mut Option<T>,value:T,q:&mut BTreeMap<u128,W>,
    reserved:&mut bool,next:u128,Ghost(live):Ghost<Set<u128>>) -> (out:Option<(u128,W)>)
    requires old(slot).is_none(), btree_map_wf(old(q)), valid(old(q)@,live,next,false,*old(reserved)),
    ensures *final(slot)==Some(value), btree_map_wf(final(q)),
        valid(final(q)@,live,next,true,*final(reserved)),
        selected(old(q)@,final(q)@,out),
{
    let mut guard=Some(value);
    return_owned_guard(slot,&mut guard,q,reserved,next,Ghost(live))
}

// Linear payload travels through a guard, cancellation forwarding,
// an attempted fast-path theft, and the eventual successor.
fn cancelled_handoff<T>(value:T) -> (out:T)
    ensures out==value,
{
    let (pointer,Tracked(perm))=PPtr::new(value);
    let mut slot=Some(pointer);
    let mut busy=false;
    let mut q=BTreeMap::<u128,u8>::new();
    let mut next=0u128;
    let owner=take_unreserved(&mut slot,busy).unwrap();
    let mut a=None;
    let mut b=None;
    assert(fresh(q@,next));
    let _=poll_lock(&mut slot,&mut busy,&mut q,&mut next,&mut a,2);
    let _=poll_lock(&mut slot,&mut busy,&mut q,&mut next,&mut b,3);
    let ghost live=q@.dom();
    assert(valid(q@,live,next,false,busy));
    let ghost initial=q@;
    let selected=return_guard(&mut slot,owner,&mut q,&mut busy,next,Ghost(live));
    assert(initial.contains_key(0u128));
    assert(selected.is_some());
    assert(selected.unwrap().0<=0u128);
    assert(selected==Some((0u128,2u8)));
    let (old,wake)=cancel_lock(&mut q,&mut busy,&mut a);
    let ghost rest=initial.remove(0u128).remove(0u128);
    assert(rest.contains_key(1u128));
    assert(wake.is_some());
    assert(rest.contains_key(wake.unwrap().0));
    assert(wake.unwrap().0==1u128);
    assert(old.is_none() && wake==Some((1u128,3u8)));
    let theft=take_unreserved(&mut slot,busy);
    assert(theft.is_none());
    assert(fresh(q@,next));
    let (granted,unused)=poll_lock(&mut slot,&mut busy,&mut q,&mut next,&mut b,4);
    assert(unused==Some(4u8) && !busy);
    let (nothing,again)=cancel_lock(&mut q,&mut busy,&mut b);
    assert(nothing.is_none() && again.is_none());
    granted.unwrap().into_inner(Tracked(perm))
}
}

verus! {
proof fn initial<W>(q:Map<u128,W>)
    requires q==Map::<u128,W>::empty(),
    ensures valid(q,Set::<u128>::empty(),0,true,false),
{
    assert(q.dom() =~= Set::<u128>::empty());
}

fn try_acquire<T,W>(slot:&mut Option<T>,reserved:bool, next:u128,
    Ghost(q):Ghost<Map<u128,W>>, Ghost(live):Ghost<Set<u128>>)
    -> (out:Option<T>)
    requires valid(q,live,next,old(slot).is_some(),reserved),
    ensures valid(q,live,next,final(slot).is_some(),reserved),
        out.is_some()==(old(slot).is_some() && !reserved),
        out.is_some() ==> out==*old(slot) && final(slot).is_none() && live.is_empty(),
        out.is_none() ==> *final(slot)==*old(slot),
{
    take_unreserved(slot,reserved)
}
}
