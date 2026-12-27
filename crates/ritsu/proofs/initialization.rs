// Reuse the concrete mutex cuts, queue and cancellation rights.
include!("mutex.rs");
#[path = "../src/sync/init_steps.rs"]
mod init_steps;
use init_steps::*;

verus! {
// OnceLock publication is represented by an immutable occupied slot.
// The held mutex guard covers the entire initialization attempt.
fn recheck<T>(published:Option<T>)->(action:Init)
    ensures (action==Init::Run)==published.is_none(),
        (action==Init::Read)==published.is_some(),
{
    let mut queue=BTreeMap::<u128,u8>::new();
    let mut next=0u128;
    let mut slot=Some(());
    let mut reserved=false;
    let mut ticket=None;
    let action=init_step(false,false);
    assert(action==Init::Acquire);
    let owns=take_unreserved(&mut slot,reserved).is_some();
    let run=init_step(false,owns);
    assert(run==Init::Run);
    assert(fresh(queue@,next));
    let blocked=poll_lock(&mut slot,&mut reserved,&mut queue,&mut next,&mut ticket,1);
    assert(blocked.0.is_none() && ticket==Some(0u128));
    slot=Some(());
    assert(queue@.contains_key(0u128));
    assert(!Map::<u128,u8>::empty().contains_key(0u128));
    let selected=select_lock(&mut queue,&mut reserved);
    assert(selected.is_some());
    assert(selected.unwrap().0==0u128);
    assert(queue@ =~= Map::<u128,u8>::empty());
    assert(fresh(queue@,next));
    let granted=poll_lock(&mut slot,&mut reserved,&mut queue,&mut next,&mut ticket,2);
    assert(granted.0.is_some() && slot.is_none() && ticket.is_none());
    init_step(published.is_some(),granted.0.is_some())
}

fn closed_round<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,first:W,later:W)
    -> (out:(W,W))
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(next)), *old(next)<u128::MAX-1,
    ensures out==(first,later),
{
    let mut ticket=Some(book(q,next,first));
    let end=*next;
    let mut batch=detach(q);
    assert(fresh(q@,*next));
    let id=book(q,next,later);
    let old=withdraw(&mut batch,ticket.unwrap()).unwrap();
    let mut single=BTreeMap::<u128,()>::new();
    assert(condition_owners(q@,single@,end));
    let (retired,forwarded)=cancel_condition(q,&mut single,&mut ticket,end);
    assert(retired.is_none() && forwarded.is_none());
    let new=withdraw(q,id).unwrap();
    (old,new)
}
}

verus! {
// Pending waiters and single selections have disjoint owners. A ticket
// missing from both maps is eligible here only as a broadcast recipient.
spec fn condition_owners<W>(q:Map<u128,W>,single:Map<u128,()>,end:u128)->bool {
    forall|i:u128| #[trigger] q.contains_key(i) ==> i>=end && !single.contains_key(i)
}

fn notify_condition<W>(q:&mut BTreeMap<u128,W>,single:&mut BTreeMap<u128,()>,end:u128)
    ->(out:Option<(u128,W)>)
    requires btree_map_wf(old(q)),btree_map_wf(old(single)),
        condition_owners(old(q)@,old(single)@,end),
    ensures btree_map_wf(final(q)),btree_map_wf(final(single)),
        condition_owners(final(q)@,final(single)@,end),
        match out {
            Some((k,w))=>old(q)@.contains_key(k) && old(q)@[k]==w
                && final(q)@==old(q)@.remove(k) && final(single)@==old(single)@.insert(k,())
                && forall|i:u128| #[trigger] old(q)@.contains_key(i) ==> k<=i,
            None=>old(q)@==Map::<u128,W>::empty() && final(q)@==old(q)@
                && final(single)@==old(single)@,
        },
{
    let pick=extract(q);
    grant_single(single,&pick);
    pick
}

// A single selection keeps its identity across every later broadcast.
// Cancelling it transfers to the oldest current waiter, if any. A batch
// recipient may never forward its wake to the next round.
fn cancel_condition<W>(q:&mut BTreeMap<u128,W>,single:&mut BTreeMap<u128,()>,
    ticket:&mut Option<u128>,end:u128)->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),btree_map_wf(old(single)),
        condition_owners(old(q)@,old(single)@,end),old(ticket).is_some(),
        old(q)@.contains_key(old(ticket).unwrap()) || old(single)@.contains_key(old(ticket).unwrap())
            || old(ticket).unwrap()<end,
    ensures btree_map_wf(final(q)),btree_map_wf(final(single)),final(ticket).is_none(),
        condition_owners(final(q)@,final(single)@,end),
        ({
            let id=old(ticket).unwrap();
            &&& !final(single)@.contains_key(id)
            &&& out.0.is_some()==old(q)@.contains_key(id)
            &&& out.1.is_some()==(old(single)@.contains_key(id) && old(q)@!=Map::<u128,W>::empty())
            &&& match out.1 {
                Some((k,w))=>old(q)@.contains_key(k) && old(q)@[k]==w
                    && final(q)@==old(q)@.remove(k)
                    && final(single)@==old(single)@.remove(id).insert(k,())
                    && forall|i:u128| #[trigger] old(q)@.contains_key(i) ==> k<=i,
                None=>final(single)@==old(single)@.remove(id) && final(q)@==old(q)@.remove(id),
            }
        }),
{
    let id=ticket.unwrap();
    let (prior,selected)=abandon(q,ticket);
    if selected {assert(q@ =~= old(q)@);}
    let boundary=finish_single(single,id,end);
    let transfer=redirect(selected,id,boundary);
    assert(transfer==old(single)@.contains_key(id));
    let wake=if transfer {extract(q)} else {None};
    grant_single(single,&wake);
    (prior,wake)
}
}

verus! {
// Arbitrary current observer identity. A publication ordered before
// the protected recheck suppresses enrollment. Otherwise the observer
// is either created once or reused by every later subscriber.
fn subscribe_cell(slot:&mut Option<u64>,published:bool,candidate:u64)->(out:Option<u64>)
    ensures if published {
        out.is_none() && *final(slot)==*old(slot)
    } else {
        out.is_some() && out==*final(slot)
        && out==if old(slot).is_some(){*old(slot)}else{Some(candidate)}
    },
{
    if published { return None; }
    if slot.is_none() {
        install_observer(slot,candidate);
    }
    *slot
}

fn publication_order(slot:&mut Option<u64>,first:u64,second:u64,cut:u8)
    ->(out:(Option<u64>,Option<u64>,Option<u64>))
    requires cut<=2,
    ensures final(slot).is_none(),
        out.0.is_some()==(cut>=1),out.1.is_some()==(cut==2),
        out.0.is_some() ==> out.0==out.2,
        out.1.is_some() ==> out.1==out.2,
        out.2==if old(slot).is_some() || cut==0 {*old(slot)} else {Some(first)},
{
    let a=subscribe_cell(slot,cut==0,first);
    let b=subscribe_cell(slot,cut<=1,second);
    let fired=publish_observers(slot);
    let late=subscribe_cell(slot,true,second);
    assert(late.is_none());
    (a,b,fired)
}
}

verus! {
// A condvar waiter selected by notify_one can also own the reservation
// of its reacquisition future. These are different rights, even when
// both queues used the same numeric ticket. No callback is invoked in
// this cut. Reentrant changes are allowed between the two withdrawals by
// supplying the condition state *at* the second withdrawal.
fn abandon_reacquisition<M,C>(locks:&mut BTreeMap<u128,M>,reserved:&mut bool,
    lock_id:&mut Option<u128>,next:u128,Ghost(live):Ghost<Set<u128>>,
    conditions:&mut BTreeMap<u128,C>,single:&mut BTreeMap<u128,()>,
    right:&mut Option<u128>,end:u128)
    ->(out:(Option<(u128,M)>,Option<(u128,C)>))
    requires btree_map_wf(old(locks)),valid(old(locks)@,live,next,true,*old(reserved)),
        old(lock_id).is_some(),live.contains(old(lock_id).unwrap()),
        !old(locks)@.contains_key(old(lock_id).unwrap()),
        btree_map_wf(old(conditions)),btree_map_wf(old(single)),
        condition_owners(old(conditions)@,old(single)@,end),
        old(right).is_some(),old(single)@.contains_key(old(right).unwrap()),
    ensures final(lock_id).is_none(),final(right).is_none(),
        btree_map_wf(final(locks)),btree_map_wf(final(conditions)),btree_map_wf(final(single)),
        valid(final(locks)@,live.remove(old(lock_id).unwrap()),next,true,*final(reserved)),
        condition_owners(final(conditions)@,final(single)@,end),
        selected(old(locks)@,final(locks)@,out.0),
        selected(old(conditions)@,final(conditions)@,out.1),
        !final(single)@.contains_key(old(right).unwrap()),
        final(single)@==match out.1 {
            Some((k,_))=>old(single)@.remove(old(right).unwrap()).insert(k,()),
            None=>old(single)@.remove(old(right).unwrap()),
        },
{
    let (removed,turn)=drop_future(locks,reserved,lock_id,true,next,Ghost(live));
    assert(removed.is_none());
    let ghost id=right.unwrap();
    assert(!conditions@.contains_key(id));
    let (old_wake,notification)=cancel_condition(conditions,single,right,end);
    assert(old_wake.is_none());
    if notification.is_none() {
        assert(old(conditions)@==Map::<u128,C>::empty());
        assert(conditions@ =~= old(conditions)@);
    }
    (turn,notification)
}
}

verus! {
// Success dual to abandon_reacquisition. The selected mutex ticket
// transfers the actual payload before the condition right is disarmed.
// A broadcast may have advanced the watermark in the meantime.
fn complete_reacquisition<T,M,C>(slot:&mut Option<T>,locks:&BTreeMap<u128,M>,
    reserved:&mut bool,lock_id:&mut Option<u128>,next:u128,Ghost(live):Ghost<Set<u128>>,
    conditions:&BTreeMap<u128,C>,single:&mut BTreeMap<u128,()>,right:&mut Option<u128>,end:u128)
    ->(value:T)
    requires btree_map_wf(locks),valid(locks@,live,next,old(slot).is_some(),*old(reserved)),
        old(lock_id).is_some(),live.contains(old(lock_id).unwrap()),
        !locks@.contains_key(old(lock_id).unwrap()),
        btree_map_wf(old(single)),condition_owners(conditions@,old(single)@,end),
        old(right).is_some(),old(single)@.contains_key(old(right).unwrap()) || old(right).unwrap()<end,
    ensures Some(value)==*old(slot),final(slot).is_none(),!*final(reserved),
        final(lock_id).is_none(),final(right).is_none(),btree_map_wf(final(single)),
        valid(locks@,live.remove(old(lock_id).unwrap()),next,false,false),
        condition_owners(conditions@,final(single)@,end),
        final(single)@==old(single)@.remove(old(right).unwrap()),
        !conditions@.contains_key(old(right).unwrap()),
{
    proof {selected_owner(locks@,live,next,slot.is_some(),*reserved,lock_id.unwrap());}
    let (grant,prior)=claim_mutex(slot,reserved,locks,lock_id);
    assert(prior.is_none());
    let value=grant.unwrap();
    let ticket=right.unwrap();
    assert(!conditions@.contains_key(ticket));
    *right=None;
    let _=finish_single(single,ticket,0);
    assert(condition_owners(conditions@,single@,end));
    value
}
}

#[path = "../src/primitives/subscription_steps.rs"]
mod subscription_steps;

verus! {
// The retry owns a copy of WakeRight's ticket. Clearing the copy after
// selection cannot disarm cancellation while the mutex is reacquired.
fn condition_retry<W>(queue:&mut BTreeMap<u128,Option<W>>,next:&mut u128,
    single:&BTreeMap<u128,()>,right:&Option<u128>,end:u128,waker:W)
    ->(out:(bool,Option<Option<W>>))
    requires btree_map_wf(old(queue)),fresh(old(queue)@,*old(next)),
        condition_owners(old(queue)@,single@,end),right.is_some(),
        old(queue)@.contains_key(right.unwrap()) || single@.contains_key(right.unwrap())
            || right.unwrap()<end,
    ensures btree_map_wf(final(queue)),fresh(final(queue)@,*final(next)),
        *final(next)==*old(next),condition_owners(final(queue)@,single@,end),
        if old(queue)@.contains_key(right.unwrap()) {
            final(queue)@==old(queue)@.insert(right.unwrap(),Some(waker))
                && out==(false,Some(old(queue)@[right.unwrap()]))
        } else {
            final(queue)@==old(queue)@ && out==(true,Some(Some(waker)))
                && (single@.contains_key(right.unwrap()) || right.unwrap()<end)
        },
{
    let mut registration=*right;
    subscription_steps::poll_retry(queue,next,&mut registration,Some(waker),true)
}

// Releasing the guard can run a notifier before the waiter's first
// waker is installed. It sees the ticket, although no observer exists.
// A later arrival still receives that single on selected cancellation.
fn signal_in_release_gap<W>(watermark:u128,first:W,later:W)
    ->(out:(Option<Option<W>>,Option<(u128,Option<W>)>))
    requires watermark<u128::MAX-1,
    ensures out==(Some(Some(first)),Some(((watermark+1) as u128,Some(later)))),
{
    let mut queue=BTreeMap::<u128,Option<W>>::new();
    let mut single=BTreeMap::<u128,()>::new();
    let mut next=watermark;
    let id=book(&mut queue,&mut next,None);
    let mut right=Some(id);
    assert(condition_owners(queue@,single@,watermark));
    assert(queue@.contains_key(id));
    assert(!Map::<u128,Option<W>>::empty().contains_key(id));
    let picked=notify_condition(&mut queue,&mut single,watermark);
    assert(picked==Some((id,None)));
    assert(queue@ =~= Map::<u128,Option<W>>::empty());
    assert(single@.contains_key(id));
    let fresh_id=book(&mut queue,&mut next,Some(later));
    assert(condition_owners(queue@,single@,watermark));
    let (ready,unused)=condition_retry(&mut queue,&mut next,&single,&right,watermark,first);
    assert(ready && right==Some(id));
    assert(queue@.contains_key(fresh_id));
    assert(!Map::<u128,Option<W>>::empty().contains_key(fresh_id));
    let (retired,forward)=cancel_condition(&mut queue,&mut single,&mut right,watermark);
    assert(retired.is_none() && forward.is_some());
    assert(single@.contains_key(fresh_id) && !single@.contains_key(id));
    (unused,forward)
}
}
