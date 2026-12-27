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
