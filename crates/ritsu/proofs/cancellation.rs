// The subscriber holds the same map lock used to detach the batch.
// The winning swap can precede detachment. A registration that already
// observed false still owns the lock until it finishes installing.
include!("subscription.rs");
mod withdrawal { include!("../../verus-async/proofs/shared/withdrawal.rs"); }
include!("../../verus-async/src/cancellation.rs");
use vstd::atomic::{PAtomicBool,PermissionBool};
use vstd::simple_pptr::PPtr;

verus! {
fn cancel_once<W>(flag:&PAtomicBool, Tracked(state):Tracked<&mut PermissionBool>,
    q:&mut BTreeMap<u128,W>) -> (out:Option<BTreeMap<u128,W>>)
    requires old(state).id()==flag.id(), btree_map_wf(old(q)),
    ensures final(state).id()==flag.id(), final(state).value(), btree_map_wf(final(q)),
        if old(state).value() {
            out.is_none() && final(q)@==old(q)@
        } else {
            out.is_some() && btree_map_wf(&out.unwrap()) && out.unwrap()@==old(q)@
            && final(q)@==Map::<u128,W>::empty()
        },
{
    let permission=Tracked(state);
    sticky_broadcast!(publish flag.swap(permission,true),detach(q))
}

fn poll_token<W>(flag:&PAtomicBool,Tracked(state):Tracked<&PermissionBool>,
    q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,observer:W)
    -> (out:(bool,Option<W>))
    requires state.id()==flag.id(), btree_map_wf(old(q)),
        fresh(old(q)@,*old(next)), !state.value() ==> *old(next)<u128::MAX,
        !state.value() && old(ticket).is_some() ==> old(q)@.contains_key(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)), fresh(final(q)@,*final(next)),
        out.0==state.value(),
        if state.value() {
            *final(ticket)==*old(ticket) && *final(next)==*old(next)
                && final(q)@==old(q)@ && out.1==Some(observer)
        } else if old(ticket).is_some() {
            let key=old(ticket).unwrap();
            *final(ticket)==*old(ticket) && *final(next)==*old(next)
                && final(q)@==old(q)@.insert(key,observer) && out.1==Some(old(q)@[key])
        } else {
            *final(ticket)==Some(*old(next)) && *final(next)==*old(next)+1
                && final(q)@==old(q)@.insert(*old(next),observer) && out.1.is_none()
        },
{
    let permission=Tracked(state);
    sticky_broadcast!(listen flag.load(permission),observer,
        poll_retry(q,next,ticket,observer,false))
}

// One HTTP/2 park while this token is active. Equal observer IDs mean
// will_wake identified the same task. A new alarm may force a refresh too.
fn retained_observer(previous:u64, current:u64, refresh:bool)
    requires !refresh ==> previous == current,
{
    let (flag,Tracked(mut state))=PAtomicBool::new(false);
    let mut queue=BTreeMap::new();
    let mut next=0u128;
    let mut ticket=None;
    assert(fresh(queue@,next));
    let first=poll_token(&flag,Tracked(&state),&mut queue,&mut next,&mut ticket,previous);
    assert(!first.0);
    let id=ticket.unwrap();
    if refresh {
        let updated=poll_token(&flag,Tracked(&state),&mut queue,&mut next,&mut ticket,current);
        assert(!updated.0 && updated.1==Some(previous));
    }
    assert(ticket==Some(id) && next==1);
    let batch=cancel_once(&flag,Tracked(&mut state),&mut queue).unwrap();
    assert(batch@.contains_key(id) && batch@[id]==current);
}

// Either the listener gets its replacement back from withdrawal, or the
// detached batch alone owns it. Further callers cannot take another batch.
fn observer_lifetime<T>(initial:T, replacement:T, late:T, withdrawn:bool)
    -> (out:(T,T,T))
    ensures out==(initial,replacement,late),
{
    let (flag,Tracked(mut state))=PAtomicBool::new(false);
    let (first,Tracked(a))=PPtr::new(initial);
    let (second,Tracked(b))=PPtr::new(replacement);
    let (third,Tracked(c))=PPtr::new(late);
    let mut queue=BTreeMap::new();
    let mut next=0u128;
    let mut ticket=None;
    assert(fresh(queue@,next));
    let registered=poll_token(&flag,Tracked(&state),&mut queue,&mut next,&mut ticket,first);
    assert(!registered.0 && registered.1.is_none());
    let refreshed=poll_token(&flag,Tracked(&state),&mut queue,&mut next,&mut ticket,second);
    let first=refreshed.1.unwrap().into_inner(Tracked(a));
    let id=ticket.unwrap();
    let removed=if withdrawn {
        let key=withdrawal::claim(&mut ticket).unwrap();
        withdraw(&mut queue,key)
    } else {None};
    let mut batch=cancel_once(&flag,Tracked(&mut state),&mut queue).unwrap();
    let duplicate=cancel_once(&flag,Tracked(&mut state),&mut queue);
    assert(duplicate.is_none());
    let current=if withdrawn {
        assert(batch@ =~= Map::<u128,PPtr<T>>::empty());
        removed.unwrap()
    } else {
        let observer=withdraw(&mut batch,id).unwrap();
        assert(batch@ =~= Map::<u128,PPtr<T>>::empty());
        let key=withdrawal::claim(&mut ticket).unwrap();
        let after=withdraw(&mut queue,key);
        assert(after.is_none());
        observer
    };
    assert(ticket.is_none());
    let second=current.into_inner(Tracked(b));
    let mut arrived=None;
    assert(fresh(queue@,next));
    let ready=poll_token(&flag,Tracked(&state),&mut queue,&mut next,&mut arrived,third);
    assert(ready.0 && arrived.is_none() && queue@==Map::<u128,PPtr<T>>::empty());
    let last=ready.1.unwrap().into_inner(Tracked(c));
    (first,second,last)
}

// Publication between the fast check and subscription cannot strand an
// observer, even when the cancelling thread has not detached yet.
fn delayed_detach<W>(w:W, q:&mut BTreeMap<u128,W>, next:&mut u128)->(out:(W,BTreeMap<u128,W>))
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(next)), *old(next)<u128::MAX,
    ensures out.0==w, out.1@==old(q)@, final(q)@==Map::<u128,W>::empty(),
{
    let (flag,Tracked(mut state))=PAtomicBool::new(false);
    let seen=flag.load(Tracked(&state));
    assert(!seen);
    let first=flag.swap(Tracked(&mut state),true);
    let mut ticket=None;
    let observation=poll_token(&flag,Tracked(&state),q,next,&mut ticket,w);
    assert(observation.0 && ticket.is_none());
    let batch=sticky_broadcast!(publish first,detach(q));
    (observation.1.unwrap(),batch.unwrap())
}
}

verus! {
// The target belongs to the detached finite batch, hence earlier
// callbacks cannot be replenished by another caller. The real wake
// iterator must visit keys in order and callbacks must relinquish control.
fn selected_observer<W>(q:&mut BTreeMap<u128,W>, target:u128, next:&mut u128, latest:W)
    -> (out:W)
    requires btree_map_wf(old(q)), old(q)@.contains_key(target),
        fresh(old(q)@,*old(next)), *old(next)<u128::MAX,
    ensures out==latest, final(q)@==Map::<u128,W>::empty(),
{
    let (flag,Tracked(mut state))=PAtomicBool::new(false);
    let mut detached=cancel_once(&flag,Tracked(&mut state),q).unwrap();
    service_bound(&mut detached,target);
    assert(!detached@.contains_key(target));
    let mut ticket=Some(target);
    assert(fresh(q@,*next));
    let observed=poll_token(&flag,Tracked(&state),q,next,&mut ticket,latest);
    assert(observed.0);
    let old=withdraw(q,ticket.unwrap());
    assert(old.is_none());
    assert(q@ =~= Map::<u128,W>::empty());
    observed.1.unwrap()
}
}

verus! {
// A repoll may complete while an earlier callback is running. The
// detached callback remains owned by the publisher even after the
// listener has dropped its ticket and returned the unused observer.
fn repoll_before_callback<T>(original:T,latest:T)->(out:(T,T))
    ensures out==(original,latest),
{
    let (flag,Tracked(mut state))=PAtomicBool::new(false);
    let (first,Tracked(delivery))=PPtr::new(original);
    let (last,Tracked(unused))=PPtr::new(latest);
    let mut q=BTreeMap::new();
    let mut ticket=None;
    let mut next=u128::MAX-1;
    assert(fresh(q@,next));
    let registered=poll_token(&flag,Tracked(&state),&mut q,&mut next,&mut ticket,first);
    assert(registered==(false,None::<PPtr<T>>) && next==u128::MAX);
    let mut batch=cancel_once(&flag,Tracked(&mut state),&mut q).unwrap();
    let observed=poll_token(&flag,Tracked(&state),&mut q,&mut next,&mut ticket,last);
    assert(observed.0);
    let latest=observed.1.unwrap().into_inner(Tracked(unused));
    let id=ticket.unwrap();
    let old=withdraw(&mut q,id);
    assert(old.is_none());
    assert(ahead(batch@,id) =~= Set::<u128>::empty());
    let (key,delivered)=service(&mut batch,id);
    assert(key==id);
    let original=delivered.into_inner(Tracked(delivery));
    (original,latest)
}
}
