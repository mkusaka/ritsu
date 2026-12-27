// Relate each live channel subscription to the physical waiting map.
// Dispatch, cancellation, spurious polls and retry after barging all
// preserve this partition. A selected subscription owns a retry only.
include!("grant.rs");
#[path = "../src/primitives/subscription_steps.rs"]
mod subscription_steps;
use subscription_steps::poll_retry;

verus! {
spec fn live_ok<W>(q:Map<u128,W>, live:Set<u128>, next:u128) -> bool {
    q.dom().subset_of(live) && forall|i:u128| #[trigger] live.contains(i) ==> i<next
}

spec fn remove_ticket(live:Set<u128>, t:Option<u128>) -> Set<u128> {
    match t { None => live, Some(k) => live.remove(k) }
}
spec fn add_ticket(live:Set<u128>, t:Option<u128>) -> Set<u128> {
    match t { None => live, Some(k) => live.insert(k) }
}

fn repoll_channel<W>(q:&mut BTreeMap<u128,W>, next:&mut u128, ticket:&mut Option<u128>,
    value:W, ready:bool, Ghost(live):Ghost<Set<u128>>) -> (out:(bool,Option<W>))
    requires btree_map_wf(old(q)), live_ok(old(q)@,live,*old(next)), *old(next)<u128::MAX ||
        ready || (old(ticket).is_some() && old(q)@.contains_key(old(ticket).unwrap())),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),
        ({
            let now = add_ticket(remove_ticket(live,*old(ticket)),*final(ticket));
            live_ok(final(q)@,now,*final(next))
            && now.difference(final(q)@.dom()) == remove_ticket(live.difference(old(q)@.dom()),*old(ticket))
            && out.0 == final(ticket).is_none()
            && (!out.0 ==> final(q)@.contains_key(final(ticket).unwrap()))
        }),
{
    assert(fresh(q@,*next));
    let out=poll_retry(q,next,ticket,value,ready);
    let ghost now = add_ticket(remove_ticket(live,*old(ticket)),*ticket);
    assert(q@.dom().subset_of(now));
    assert(now.difference(q@.dom()) =~= remove_ticket(live.difference(old(q)@.dom()),*old(ticket)));
    out
}

// The live set is unchanged by a FIFO selection. Exactly one selected
// retry is added, and the tracked rank falls if the target remains queued.
fn dispatch<W>(q:&mut BTreeMap<u128,W>, target:u128, next:u128, Ghost(live):Ghost<Set<u128>>)
    -> (out:(u128,W))
    requires btree_map_wf(old(q)), live_ok(old(q)@,live,next), old(q)@.contains_key(target),
    ensures btree_map_wf(final(q)), live_ok(final(q)@,live,next),
        live.difference(final(q)@.dom()) == live.difference(old(q)@.dom()).insert(out.0),
        !live.difference(old(q)@.dom()).contains(out.0),
        out.0==target || ahead(final(q)@,target).len()<ahead(old(q)@,target).len(),
{
    let (id,w) = extract(q).unwrap();
    assert(live.difference(q@.dom()) =~= live.difference(old(q)@.dom()).insert(id));
    if id != target {
        assert(id < target);
        proof { rank_after_removal(old(q)@,id,target); }
    }
    (id,w)
}

fn cancel_channel<W>(q:&mut BTreeMap<u128,W>, ticket:&mut Option<u128>, next:u128,
    Ghost(live):Ghost<Set<u128>>) -> (out:(Option<W>,bool))
    requires btree_map_wf(old(q)), live_ok(old(q)@,live,next),
        old(ticket).is_some(), live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)), final(ticket).is_none(),
        ({
            let id = old(ticket).unwrap();
            live_ok(final(q)@,live.remove(id),next)
            && live.remove(id).difference(final(q)@.dom()) == live.difference(old(q)@.dom()).remove(id)
            && out.1 == live.difference(old(q)@.dom()).contains(id)
            && out.1 == out.0.is_none()
        }),
{
    let id=ticket.unwrap();
    let out=abandon(q,ticket);
    assert(live.remove(id).difference(q@.dom()) =~= live.difference(old(q)@.dom()).remove(id));
    out
}
}

verus! {
// The last representable reservation can be refreshed, detached and
// observed without allocating a successor. A fresh ready caller also
// completes without changing the exhausted counter.
fn final_ticket<W>(first:W,second:W,last:W,other:W)->(out:(W,W,W,W))
    ensures out==(first,second,last,other),
{
    let mut queue=BTreeMap::new();
    let mut next=u128::MAX-1;
    let mut ticket=None;
    assert(fresh(queue@,next));
    let _=poll_retry(&mut queue,&mut next,&mut ticket,first,false);
    assert(next==u128::MAX);
    let replaced=poll_retry(&mut queue,&mut next,&mut ticket,second,false);
    assert(!replaced.0);
    let mut batch=detach(&mut queue);
    let selected=withdraw(&mut batch,ticket.unwrap());
    assert(fresh(queue@,next));
    let completion=poll_retry(&mut queue,&mut next,&mut ticket,last,true);
    let fresh=poll_retry(&mut queue,&mut next,&mut ticket,other,true);
    assert(completion.0 && fresh.0 && ticket.is_none() && next==u128::MAX);
    (replaced.1.unwrap(),selected.unwrap(),completion.1.unwrap(),fresh.1.unwrap())
}
}
