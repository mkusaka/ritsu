// scripts/vacancy-proof.py loads the production vacancy map module and
// supplies the retry branch and error accessors.
#![allow(dead_code)]
use vstd::prelude::*;
use vstd::std_specs::btree::*;
use std::collections::BTreeMap;
use std::task::Poll;
fn main() {}

#[path = "../src/runtime/vacancy_map.rs"] mod vacancy_map;

verus! {
struct Queue<W> {
    next:u64,
    parked:BTreeMap<u64,W>,
}

spec fn valid<W>(q:Queue<W>)->bool {
    &&& btree_map_wf(&q.parked)
    &&& forall|k:u64| #[trigger] q.parked@.contains_key(k) ==> 0<k<=q.next
}

fn register<W>(queue:&mut Queue<W>,ticket:&mut Option<u64>,waker:W)->(old_wake:Option<W>)
    requires valid(*old(queue)),match *old(ticket) {
        None=>old(queue).next<u64::MAX,Some(k)=>0<k<=old(queue).next,
    },
    ensures valid(*final(queue)),final(ticket).is_some(),({
        let id=final(ticket).unwrap();
        let m=old(queue).parked@;
        &&& 0<id<=final(queue).next
        &&& old(ticket).is_some() ==> *old(ticket)==*final(ticket) && final(queue).next==old(queue).next
        &&& old(ticket).is_none() ==> id==old(queue).next+1 && id==final(queue).next && !m.contains_key(id)
        &&& effect(m,final(queue).parked@,Edit::Register(id,waker))
        &&& final(queue).parked@==m.insert(id,waker)
        &&& old_wake==if m.contains_key(id) {Some(m[id])} else {None}
    }),
{
    vacancy_map::register(&mut queue.parked,&mut queue.next,ticket,waker)
}

// The bool is a pending call to wake_oldest. There is no requirement
// that the next queue is still the one observed during withdrawal.
fn cancel<W>(queue:&mut Queue<W>,ticket:Option<u64>)->(out:(Option<W>,bool))
    requires valid(*old(queue)),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,match ticket {
        None=>out==(None,false) && final(queue).parked@==old(queue).parked@,
        Some(k)=>{
            let m=old(queue).parked@;
            &&& effect(m,final(queue).parked@,Edit::Drop(k))
            &&& final(queue).parked@==m.remove(k)
            &&& out==if m.contains_key(k) {(Some(m[k]),false)} else {(None,true)}
        }
    },
{
    let Some(id)=ticket else {return (None,false)};
    vacancy_map::remove(&mut queue.parked,id)
}

// Project std pop_first to the minimum key and its removal, both
// under the same lock. The key ordering is a standard library premise.
fn forward<W>(queue:&mut Queue<W>,due:bool,key:Option<u64>)->(out:Option<(u64,W)>)
    requires valid(*old(queue)),first(old(queue).parked@,key),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        out.is_some()==(due && key.is_some()),
        due ==> effect(old(queue).parked@,final(queue).parked@,Edit::Wake(key)),
        match out {
            None=>final(queue).parked@==old(queue).parked@,
            Some((id,w))=>Some(id)==key && old(queue).parked@[id]==w &&
                final(queue).parked@==old(queue).parked@.remove(id),
        },
{
    if due {
        if let Some(id)=key {return Some((id,queue.parked.remove(&id).unwrap()));}
    }
    None
}

fn close<W>(queue:&mut Queue<W>)->(out:BTreeMap<u64,W>)
    requires valid(*old(queue)),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        btree_map_wf(&out),out@==old(queue).parked@,final(queue).parked@==Map::<u64,W>::empty(),
        effect(old(queue).parked@,final(queue).parked@,Edit::Close),
{
    vacancy_map::detach(&mut queue.parked)
}

#[derive(PartialEq,Eq,Structural)]
enum SpawnErrorKind { Full, Closed, InvalidWorker }
struct SpawnError<F> { kind:SpawnErrorKind,future:F }
impl<F> SpawnError<F> {
    fn is_full(&self)->(out:bool)
        ensures out==(self.kind==SpawnErrorKind::Full),
    { // FULL
    }
    fn into_inner(self)->(out:F)
        ensures out==self.future,
    { // INNER
    }
}

// The observed outcomes of a finite scan. A close after the claim
// recovers the value as checked by atomic_fleet::submit_cut and
// worker_reclaimed::refused_offer. Each new attempt owns the same F.
#[derive(Clone,Copy,PartialEq,Eq,Structural)]
enum Offer { Closed,Full,Raced,Accepted }

spec fn verdict(offers:Seq<Offer>)->Option<SpawnErrorKind> {
    if offers.contains(Offer::Accepted) {None}
    else if offers.contains(Offer::Full) {Some(SpawnErrorKind::Full)}
    else {Some(SpawnErrorKind::Closed)}
}
fn publish<F>(future:F,outcome:Offer)->(out:Result<F,F>)
    requires outcome==Offer::Raced || outcome==Offer::Accepted,
    ensures out==if outcome==Offer::Raced {Err(future)} else {Ok(future)},
{
    if outcome==Offer::Raced {Err(future)} else {Ok(future)}
}

fn submit<F>(input:F,offers:&Vec<Offer>)->(out:Result<F,SpawnError<F>>)
    ensures out==match verdict(offers@) {
        None=>Ok(input),
        Some(kind)=>Err(SpawnError{kind,future:input}),
    },
{
    let mut future=input;
    // INIT
    let mut i=0usize;
    while i<offers.len()
        invariant i<=offers.len(),future==input,
            forall|j:int|0<=j<i ==> #[trigger] offers@[j]!=Offer::Accepted,
            kind==if exists|j:int|0<=j<i && #[trigger] offers@[j]==Offer::Full {
                SpawnErrorKind::Full
            } else {SpawnErrorKind::Closed},
        decreases offers.len()-i,
    {
        let outcome=offers[i];
        assert(offers@.contains(outcome));
        i+=1;
        // STEP
    }
    Err(SpawnError{kind,future})
}

fn retry<F>(future:&mut Option<F>,offers:&Vec<Offer>)->(out:Poll<Result<F,SpawnError<F>>>)
    requires old(future).is_some(),
    ensures match verdict(offers@) {
        Some(SpawnErrorKind::Full)=>out==Poll::Pending && *final(future)==*old(future),
        Some(k)=>out==Poll::Ready(Err(SpawnError{kind:k,future:old(future).unwrap()}))
            && final(future).is_none(),
        None=>out==Poll::Ready(Ok(old(future).unwrap())) && final(future).is_none(),
    },
{
    // RETRY
}
}

verus! {
// Rechecking after a lost attempt restores both the original message
// and the original ticket. The next release orders it before younger ids.
fn wait_cut<F,W>(queue:&mut Queue<W>,ticket:&mut Option<u64>,wake:W,
        future:&mut Option<F>,offers:&Vec<Offer>)
    ->(out:(Option<W>,Poll<Result<F,SpawnError<F>>>,usize))
    requires valid(*old(queue)),old(future).is_some(),match *old(ticket) {
        None=>old(queue).next<u64::MAX,Some(k)=>0<k<=old(queue).next,
    },
    ensures valid(*final(queue)),final(ticket).is_some(),
        out.2==final(queue).parked@.len(),out.2>0,({
            let id=final(ticket).unwrap();
            let m=old(queue).parked@;
            &&& final(queue).parked@==m.insert(id,wake)
            &&& old(ticket).is_some() ==> *final(ticket)==*old(ticket)
            &&& out.0==if m.contains_key(id) {Some(m[id])} else {None}
            &&& match verdict(offers@) {
                Some(SpawnErrorKind::Full)=>out.1==Poll::Pending && *final(future)==*old(future),
                Some(k)=>out.1==Poll::Ready(Err(SpawnError{kind:k,future:old(future).unwrap()}))
                    && final(future).is_none(),
                None=>out.1==Poll::Ready(Ok(old(future).unwrap())) && final(future).is_none(),
            }
        }),
{
    let old=register(queue,ticket,wake);
    let waiting=queue.parked.len();
    let result=retry(future,offers);
    (old,result,waiting)
}

// Modification-order indices are local to each atomic. Only the two
// SeqCst fences are ordered together. If a read is coherence-before a
// write then the preceding fence must precede the write's later fence.
// The Vstd weak-atomic model does not provide this fence rule.
struct Pair {
    registered:int, seen_count:int,
    returned:int, seen_mask:int,
    register_fence:nat, release_fence:nat,
}
spec fn fenced(p:Pair)->bool {
    &&& p.register_fence!=p.release_fence
    &&& p.seen_mask<p.returned ==> p.register_fence<p.release_fence
    &&& !cfg!(missing_register_fence_control) && p.seen_count<p.registered ==> p.release_fence<p.register_fence
}

proof fn no_double_miss<W>(p:Pair,updates:Seq<Map<u64,W>>,masks:Seq<u8>,id:u64)
    requires fenced(p),0<=p.registered<updates.len(),0<=p.seen_count<updates.len(),
        0<=p.returned<masks.len(),0<=p.seen_mask<masks.len(),
        updates[p.registered].contains_key(id),
        forall|i:int|0<=i<masks.len() ==> #[trigger] masks[i]<128,
        masks[p.returned]!=0,
    ensures updates[p.seen_count].len()>0 || masks[p.seen_mask]!=0
        || (p.registered<p.seen_count && !updates[p.seen_count].contains_key(id))
        || (p.returned<p.seen_mask && masks[p.seen_mask]==0),
{
    let m=updates[p.seen_count];
    if m.contains_key(id) {assert(m.len()>0);}
}

// The ticket disappeared after registration and before cancellation.
// Forward exactly once, selecting under a new lock acquisition. The
// witness 'later' can differ arbitrarily from the first critical section.
fn depart<W>(now:&mut Queue<W>,later:&mut Queue<W>,id:u64,first_now:Option<u64>)
        ->(out:(Option<W>,Option<(u64,W)>))
    requires valid(*old(now)),valid(*old(later)),first(old(later).parked@,first_now),
    ensures ({
        let n=old(now).parked@;
        let m=old(later).parked@;
        &&& final(now).parked@==n.remove(id)
        &&& out.0.is_some()==n.contains_key(id)
        &&& out.1.is_some()==(!n.contains_key(id) && first_now.is_some())
        &&& match out.1 {
            Some((k,w))=>m.contains_key(k) && m[k]==w && final(later).parked@==m.remove(k)
                && forall|j:u64| #[trigger] m.contains_key(j) ==> k<=j,
            None=>final(later).parked@==m,
        }
    }),
{
    let (old_wake,due)=cancel(now,Some(id));
    let next=forward(later,due,first_now);
    (old_wake,next)
}
}

// BTreeMap's consuming iterator owns the detached map. Project each
// yield to one key removal. Its iteration order need not be assumed.
// SHUTDOWN
verus! {
fn detach_cohort<W>(queue:&mut Queue<W>)->(out:BTreeMap<u64,W>)
    requires valid(*old(queue)),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        btree_map_wf(&out),out@==old(queue).parked@,final(queue).parked@==Map::<u64,W>::empty(),
        separate(detached(out@.dom())),debt(detached(out@.dom()))==2*old(queue).parked@.len(),
{
    close(queue)
}

fn yield_waker<W>(batch:&mut BTreeMap<u64,W>,id:u64,Ghost(s):Ghost<Batch>)->(out:W)
    requires separate(s),btree_map_wf(old(batch)),old(batch)@.dom()==s.queued,s.queued.contains(id),
    ensures btree_map_wf(final(batch)),out==old(batch)@[id],final(batch)@==old(batch)@.remove(id),
        ({
            let next=Batch{queued:final(batch)@.dom(),ready:s.ready.insert(id)};
            &&& progress(s,next) && separate(next)
            &&& debt(next)+1==debt(s)
            &&& !next.queued.contains(id) && next.ready.contains(id)
        }),
{
    let waker=batch.remove(&id).unwrap();
    proof {
        assert(batch@.dom() =~= s.queued.remove(id));
        assert(progress(s,dispatch(s,id)));
        pay(s,dispatch(s,id));
    }
    waker
}

// Replay the complete detached cohort using only the iterator's
// key coverage and uniqueness. Every returned entry is a wake attempt,
// including callbacks that unwind. The live queue can be edited again
// as soon as detach_cohort returns.
#[verifier::spinoff_prover]
fn consume_batch<W>(source:BTreeMap<u64,W>,order:&Vec<u64>)->(out:(BTreeMap<u64,W>,Vec<W>))
    requires btree_map_wf(&source),
        forall|id:u64| #[trigger] source@.contains_key(id) ==> order@.contains(id),
        forall|i:int| 0<=i<order.len() ==> source@.contains_key(#[trigger] order@[i]),
        order@.no_duplicates(),
    ensures out.0@==Map::<u64,W>::empty(),out.1.len()==order.len(),
        forall|i:int| 0<=i<order.len() ==> #[trigger] out.1@[i]==source@[order@[i]],
{
    let mut batch=source;
    let ghost snapshot=batch@;
    let ghost mut state=detached(snapshot.dom());
    let mut calls=Vec::<W>::new();
    let mut n=0usize;
    while n<order.len()
        invariant n<=order.len(),calls.len()==n,
            btree_map_wf(&batch),batch@.dom()==state.queued,separate(state),
            debt(state)+n==debt(detached(snapshot.dom())),
            forall|id:u64| #[trigger] batch@.contains_key(id) ==> order@.contains(id),
            order@.no_duplicates(),
            forall|i:int| 0<=i<n ==> !batch@.contains_key(#[trigger] order@[i]),
            forall|i:int| 0<=i<n ==> #[trigger] calls@[i]==snapshot[order@[i]],
            forall|i:int| n<=i<order.len() ==> batch@.contains_key(#[trigger] order@[i])
                && batch@[order@[i]]==snapshot[order@[i]],
        decreases order.len()-n,
    {
        let key=order[n];
        let ghost before=batch@;
        let call=yield_waker(&mut batch,key,Ghost(state));
        proof {
            state=Batch{queued:batch@.dom(),ready:state.ready.insert(key)};
            assert forall|i:int| n<i<order.len() implies batch@.contains_key(#[trigger] order@[i])
                && batch@[order@[i]]==snapshot[order@[i]] by {
                assert(order@[n as int]!=order@[i]);
                assert(before.contains_key(order@[i]));
            }
        }
        calls.push(call);
        n+=1;
    }
    assert forall|id:u64| !(#[trigger] batch@.contains_key(id)) by {
        if batch@.contains_key(id) {
            assert(order@.contains(id));
            let i=choose|i:int| 0<=i<order.len() && order@[i]==id;
            assert(!batch@.contains_key(order@[i]));
        }
    }
    assert(batch@ =~= Map::<u64,W>::empty());
    (batch,calls)
}

fn after_close<F,W>(queue:&mut Queue<W>,ticket:&mut Option<u64>,wake:W,future:&mut Option<F>,
        offers:&Vec<Offer>,Ghost(s):Ghost<Batch>)->(out:(Option<W>,Poll<Result<F,SpawnError<F>>>,usize))
    requires valid(*old(queue)),old(future).is_some(),separate(s),
        old(ticket).is_some(),0<old(ticket).unwrap()<=old(queue).next,s.ready.contains(old(ticket).unwrap()),
        forall|i:int|0<=i<offers.len() ==> #[trigger] offers@[i]==Offer::Closed,
    ensures final(future).is_none(),*final(ticket)==*old(ticket),valid(*final(queue)),
        final(queue).parked@==old(queue).parked@.insert(old(ticket).unwrap(),wake),
        !old(queue).parked@.contains_key(old(ticket).unwrap()) ==> out.0.is_none(),
        out.1==Poll::Ready(Err(SpawnError{kind:SpawnErrorKind::Closed,future:old(future).unwrap()})),
        ({
            let id=old(ticket).unwrap();
            let next=finished(s,id);
            &&& progress(s,next) && separate(next)
            &&& debt(next)+1==debt(s)
            &&& !next.queued.contains(id) && !next.ready.contains(id)
        }),
{
    proof {
        let id=old(ticket).unwrap();
        assert(progress(s,finished(s,id)));
        pay(s,finished(s,id));
        if offers@.contains(Offer::Accepted) {
            let i=offers@.index_of(Offer::Accepted);
            assert(offers@[i]==Offer::Closed);
        }
        if offers@.contains(Offer::Full) {
            let i=offers@.index_of(Offer::Full);
            assert(offers@[i]==Offer::Closed);
        }
    }
    wait_cut(queue,ticket,wake,future,offers)
}
}

verus! {
fn relay_selection<W>(queue:&mut Queue<W>,key:u64)->(out:(u64,W))
    requires valid(*old(queue)),first(old(queue).parked@,Some(key)),
    ensures out==(key,old(queue).parked@[key]),
        final(queue).parked@==old(queue).parked@.remove(key),
        forward_step(Relay::Owed(old(queue).parked@.len()),Relay::Chosen(final(queue).parked@.len())),
{
    forward(queue,true,Some(key)).unwrap()
}

// The selected ticket has already been taken. Dropping it must issue
// a fresh obligation. Dropping a different parked ticket must not.
fn relay_cancel<W>(queue:&mut Queue<W>,id:u64,chosen:Option<u64>)->(out:(Option<W>,bool))
    requires valid(*old(queue)),chosen.is_some() ==> !old(queue).parked@.contains_key(chosen.unwrap()),
        chosen==Some(id) || old(queue).parked@.contains_key(id),
    ensures valid(*final(queue)),out.1==(chosen==Some(id)),
        forward_step(line(old(queue).parked@.len(),chosen.is_some()),
            line(final(queue).parked@.len(),chosen.is_some() && !out.1)),
        out.0.is_some()==(!out.1),final(queue).parked@==old(queue).parked@.remove(id),
{
    cancel(queue,Some(id))
}

fn relay_claim<W,F>(queue:&mut Queue<W>,ticket:&mut Option<u64>,wake:W,
        future:&mut Option<F>,offers:&Vec<Offer>)->(out:(Option<W>,Poll<Result<F,SpawnError<F>>>,usize))
    requires valid(*old(queue)),old(ticket).is_some(),0<old(ticket).unwrap()<=old(queue).next,
        !old(queue).parked@.contains_key(old(ticket).unwrap()),old(future).is_some(),
        offers@.contains(Offer::Accepted),
    ensures *final(ticket)==*old(ticket),final(future).is_none(),
        out.1==Poll::Ready(Ok(old(future).unwrap())),
        forward_step(Relay::Chosen(old(queue).parked@.len()),Relay::Claimed),
{
    wait_cut(queue,ticket,wake,future,offers)
}
}

// The update order is the order under the vacancy mutex. Every update
// also publishes the size, so an observation indexes one of these maps.
verus! {
enum Edit<W> { Register(u64,W), Drop(u64), Wake(Option<u64>), Fallback(u64,u64,Option<u64>), Close }

spec fn successor<W>(m:Map<u64,W>,failed:u64,limit:u64,key:Option<u64>)->bool {
    &&& failed<limit
    &&& match key {
        Some(id)=>failed<id<=limit && m.contains_key(id) &&
            forall|k:u64| failed<k<=limit && #[trigger] m.contains_key(k) ==> id<=k,
        None=>forall|k:u64| failed<k<=limit ==> !(#[trigger] m.contains_key(k)),
    }
}

spec fn effect<W>(before:Map<u64,W>,after:Map<u64,W>,edit:Edit<W>)->bool {
    match edit {
        Edit::Register(k,w)=>after==before.insert(k,w),
        Edit::Drop(k)=>after==before.remove(k),
        Edit::Wake(key)=>first(before,key) &&
            after==if key.is_some() {before.remove(key.unwrap())} else {before},
        Edit::Fallback(failed,limit,key)=>successor(before,failed,limit,key) &&
            after==if key.is_some() {before.remove(key.unwrap())} else {before},
        Edit::Close=>after==Map::<u64,W>::empty(),
    }
}

spec fn issued<W>(updates:Seq<Map<u64,W>>,edits:Seq<Edit<W>>,id:u64,i:int)->bool {
    updates[i-1].contains_key(id) &&
        match edits[i] {
            Edit::Close=>true,
            Edit::Wake(key)=>key==Some(id),
            Edit::Fallback(_,_,key)=>key==Some(id),
            _=>false,
        }
}

spec fn active<W>(updates:Seq<Map<u64,W>>,edits:Seq<Edit<W>>,id:u64,start:int,tip:int)->bool {
    &&& edits.len()==updates.len() && 0<=start<=tip<updates.len()
    &&& updates[start].contains_key(id)
    &&& forall|i:int|start<i<=tip ==> #[trigger] effect(updates[i-1],updates[i],edits[i])
            && edits[i]!=Edit::<W>::Drop(id)
}

// A ticket is stable across repolls, but its observer is not. Identify
// the most recent registration for each cut that selects that ticket.
spec fn assigns<W>(edits:Seq<Edit<W>>,id:u64,i:int)->bool {
    match edits[i] {
        Edit::Register(key,_)=>key==id,
        _=>false,
    }
}

spec fn observer_cut<W>(updates:Seq<Map<u64,W>>,edits:Seq<Edit<W>>,id:u64,start:int,
        tip:int,origin:int)->bool {
    &&& start<=origin<=tip
    &&& origin==start || edits[origin]==Edit::Register(id,updates[origin][id])
    &&& forall|i:int| origin<i<=tip ==> !(#[trigger] assigns(edits,id,i))
    &&& forall|i:int| origin<=i<=tip ==> #[trigger] updates[i].contains_pair(id,updates[tip][id])
}

#[verifier::spinoff_prover]
proof fn source_of_wait<W>(updates:Seq<Map<u64,W>>,edits:Seq<Edit<W>>,id:u64,start:int,
        tip:int)->(origin:int)
    requires active(updates,edits,id,start,tip),updates[tip].contains_key(id),
    ensures observer_cut(updates,edits,id,start,tip,origin),
    decreases tip-start,
{
    if start==tip {return start;}
    assert(effect(updates[tip-1],updates[tip],edits[tip]));
    if assigns(edits,id,tip) {
        assert(edits[tip]==Edit::Register(id,updates[tip][id]));
        return tip;
    }
    let before=updates[tip-1];
    match edits[tip] {
        Edit::Register(k,_)=>{assert(k!=id);},
        Edit::Wake(Some(k))=>{assert(k!=id);},
        Edit::Fallback(_,_,Some(k))=>{assert(k!=id);},
        _=>{},
    }
    assert(before.contains_pair(id,updates[tip][id]));
    assert(active(updates,edits,id,start,tip-1));
    let prior=source_of_wait(updates,edits,id,start,tip-1);
    assert forall|i:int| prior<=i<=tip implies
        #[trigger] updates[i].contains_pair(id,updates[tip][id]) by {
        if i<tip {assert(updates[i].contains_pair(id,before[id]));}
    }
    prior
}

spec fn traced_wait<W>(updates:Seq<Map<u64,W>>,edits:Seq<Edit<W>>,id:u64,start:int,tip:int)->bool {
    exists|origin:int| #[trigger] observer_cut(updates,edits,id,start,tip,origin)
}

proof fn if_missing<W>(updates:Seq<Map<u64,W>>,edits:Seq<Edit<W>>,id:u64,start:int,tip:int)
    requires active(updates,edits,id,start,tip),!updates[tip].contains_key(id),
    ensures exists|k:int|start<k<=tip && #[trigger] issued(updates,edits,id,k),
    decreases tip-start,
{
    if updates[tip-1].contains_key(id) {
        assert(effect(updates[tip-1],updates[tip],edits[tip]));
        match edits[tip] {
            Edit::Wake(k)=>{assert(k==Some(id));},
            Edit::Fallback(_,_,k)=>{assert(k==Some(id));},
            _=>{},
        }
        assert(issued(updates,edits,id,tip));
    } else {
        if_missing(updates,edits,id,start,tip-1);
    }
}

spec fn depleted(masks:Seq<u8>,release:int)->bool {
    exists|k:int|release<k<masks.len() && #[trigger] masks[k]==0
}

fn release_check<W>(queue:&mut Queue<W>,observed:usize,id:u64,
        Ghost(updates):Ghost<Seq<Map<u64,W>>>,Ghost(edits):Ghost<Seq<Edit<W>>>,
        Ghost(masks):Ghost<Seq<u8>>,Ghost(p):Ghost<Pair>,Ghost(tip):Ghost<int>)
    ->(out:Option<(u64,W)>)
    requires valid(*old(queue)),
        fenced(p),0<=p.registered<updates.len(),0<=p.seen_count<=tip<updates.len(),
        observed==updates[p.seen_count].len(),updates[p.registered].contains_key(id),
        old(queue).parked@==updates[tip],
        p.registered<=tip ==> active(updates,edits,id,p.registered,tip),
        0<=p.returned<masks.len(),0<=p.seen_mask<masks.len(),
        forall|i:int|0<=i<masks.len() ==> #[trigger] masks[i]<128,
        masks[p.returned]!=0,masks[p.seen_mask]==0,
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        match out {
            Some((key,w))=>old(queue).parked@.contains_pair(key,w)
                && final(queue).parked@==old(queue).parked@.remove(key),
            None=>final(queue).parked@==old(queue).parked@,
        },
        p.registered<=tip && updates[tip].contains_key(id) ==>
            traced_wait(updates,edits,id,p.registered,tip),
        forall|i:int| p.registered<i<=tip && #[trigger] issued(updates,edits,id,i) ==>
            traced_wait(updates,edits,id,p.registered,i-1),
        depleted(masks,p.returned)
        || (exists|k:int|p.registered<k<=tip && #[trigger] issued(updates,edits,id,k))
        || (out.is_some() && out.unwrap().0<=id && updates[tip].contains_key(out.unwrap().0)
            && out.unwrap().1==updates[tip][out.unwrap().0]),
{
    proof {
        if p.registered<=tip && updates[tip].contains_key(id) {
            let current=source_of_wait(updates,edits,id,p.registered,tip);
            assert(observer_cut(updates,edits,id,p.registered,tip,current));
        }
        assert forall|i:int| p.registered<i<=tip && #[trigger] issued(updates,edits,id,i) implies
            traced_wait(updates,edits,id,p.registered,i-1) by {
            assert(active(updates,edits,id,p.registered,i-1));
            let prior=source_of_wait(updates,edits,id,p.registered,i-1);
            assert(observer_cut(updates,edits,id,p.registered,i-1,prior));
        }
        if !depleted(masks,p.returned) {
            assert forall|k:int|p.returned<=k<masks.len() implies #[trigger] masks[k]!=0 by {}
            no_double_miss(p,updates,masks,id);
            assert(p.seen_mask<p.returned);
            assert(p.registered<=p.seen_count);
            assert(active(updates,edits,id,p.registered,tip));
            assert(active(updates,edits,id,p.registered,p.seen_count));
            if !updates[tip].contains_key(id) {
                if_missing(updates,edits,id,p.registered,tip);
            } else if observed==0 {
                assert(!updates[p.seen_count].contains_key(id));
                if_missing(updates,edits,id,p.registered,p.seen_count);
            }
        }
    }
    if observed!=0 {
        let key=minimum(&queue.parked);
        forward(queue,true,key)
    } else {None}
}
}

// CHECKED_MINIMUM

verus! {
// The global and pinned maps need not share any ticket or cut index.
// The count loads follow the same release fence even if an intervening
// callback runs arbitrary operations against either queue.
struct Line<W> {
    updates:Seq<Map<u64,W>>,
    edits:Seq<Edit<W>>,
    pair:Pair,
    tip:int,
}

spec fn registered_line<W>(q:Queue<W>,seen:usize,id:u64,masks:Seq<u8>,h:Line<W>)->bool {
    let p=h.pair;
    &&& valid(q) && fenced(p)
    &&& 0<=p.registered<h.updates.len() && 0<=p.seen_count<=h.tip<h.updates.len()
    &&& seen==h.updates[p.seen_count].len() && h.updates[p.registered].contains_key(id)
    &&& q.parked@==h.updates[h.tip]
    &&& p.registered<=h.tip ==> active(h.updates,h.edits,id,p.registered,h.tip)
    &&& 0<=p.returned<masks.len() && 0<=p.seen_mask<masks.len()
    &&& masks[p.returned]!=0 && masks[p.seen_mask]==0
}

spec fn offered_line<W>(h:Line<W>,id:u64,out:Option<(u64,W)>)->bool {
    ||| exists|k:int|h.pair.registered<k<=h.tip && #[trigger] issued(h.updates,h.edits,id,k)
    ||| out.is_some() && out.unwrap().0<=id && h.updates[h.tip].contains_pair(out.unwrap().0,out.unwrap().1)
}

fn paired_release<W>(any:&mut Queue<W>,local:&mut Queue<W>,a:usize,b:usize,i:u64,j:u64,
        Ghost(masks):Ghost<Seq<u8>>,Ghost(x):Ghost<Line<W>>,Ghost(y):Ghost<Line<W>>)
        ->(out:(Option<(u64,W)>,Option<(u64,W)>))
    requires registered_line(*old(any),a,i,masks,x),registered_line(*old(local),b,j,masks,y),
        x.pair.returned==y.pair.returned,x.pair.release_fence==y.pair.release_fence,
        forall|k:int|0<=k<masks.len() ==> #[trigger] masks[k]<128,
    ensures depleted(masks,x.pair.returned)
        || (offered_line(x,i,out.0) && offered_line(y,j,out.1)),
{
    // RELEASE_LINES
    (general,pinned)
}
}

verus! {
enum Admission<F> {
    Settled(Result<F,SpawnError<F>>),
    Waiting(u64,F),
}

spec fn resolved<F>(input:F,outcome:Option<SpawnErrorKind>,id:u64)->Admission<F> {
    match outcome {
        None=>Admission::Settled(Ok(input)),
        Some(SpawnErrorKind::Full)=>Admission::Waiting(id,input),
        Some(kind)=>Admission::Settled(Err(SpawnError{kind,future:input})),
    }
}

// Begin after the budget checkpoint. Both scans may observe completely
// different offers. This cut has no external map removal between calls.
fn begin_wait<F,W>(queue:&mut Queue<W>,wake:W,future:F,initial:&Vec<Offer>,again:&Vec<Offer>)
    ->(out:Admission<F>)
    requires valid(*old(queue)),old(queue).next<u64::MAX,
    ensures valid(*final(queue)),({
        let id=(old(queue).next+1) as u64;
        let slow=verdict(initial@)==Some(SpawnErrorKind::Full);
        let second=verdict(again@);
        &&& out==resolved(future,if slow {second} else {verdict(initial@)},id)
        &&& final(queue).next==if slow {id} else {old(queue).next}
        &&& final(queue).parked@==if slow && second==Some(SpawnErrorKind::Full) {
            old(queue).parked@.insert(id,wake)
        } else {old(queue).parked@}
    }),
{
    let ghost before=queue.parked@;
    // ENTRY
    let mut ticket=None;
    let displaced=register(queue,&mut ticket,wake);
    let id=ticket.unwrap();
    assert(displaced.is_none());
    match retry(&mut future,again) {
        Poll::Ready(done)=>{
            let (observer,due)=cancel(queue,ticket);
            assert(observer==Some(wake) && !due);
            assert(before.insert(id,wake).remove(id) =~= before);
            Admission::Settled(done)
        }
        Poll::Pending=>Admission::Waiting(id,future.unwrap()),
    }
}
}

verus! {
// One key of an arbitrary detached map, through the end of the retry.
// Wakers are returned at the callback and disposal boundaries.
fn close_member<W,F>(queue:&mut Queue<W>,id:u64,wake:W,payload:F,offers:&Vec<Offer>)
    ->(out:(BTreeMap<u64,W>,W,W,Poll<Result<F,SpawnError<F>>>))
    requires valid(*old(queue)),old(queue).parked@.contains_key(id),
        forall|i:int|0<=i<offers.len() ==> #[trigger] offers@[i]==Offer::Closed,
    ensures valid(*final(queue)),final(queue).parked@==Map::<u64,W>::empty(),
        out.0@==old(queue).parked@.remove(id),out.1==old(queue).parked@[id],out.2==wake,
        out.3==Poll::Ready(Err(SpawnError{kind:SpawnErrorKind::Closed,future:payload})),
        debt(detached(out.0@.dom()))+2==debt(detached(old(queue).parked@.dom())),
{
    let mut batch=detach_cohort(queue);
    let ghost start=detached(batch@.dom());
    let deliver=yield_waker(&mut batch,id,Ghost(start));
    let ghost sent=Batch{queued:batch@.dom(),ready:start.ready.insert(id)};
    let mut pending=Some(payload);
    let mut ticket=Some(id);
    let (displaced,done,_)=after_close(queue,&mut ticket,wake,&mut pending,offers,Ghost(sent));
    assert(displaced.is_none());
    let (dispose,forward)=cancel(queue,ticket);
    assert(!forward);
    proof {
        assert(finished(sent,id).ready =~= Set::<u64>::empty());
        assert(finished(sent,id)==detached(batch@.dom()));
        assert(queue.parked@ =~= Map::<u64,W>::empty());
    }
    (batch,deliver,dispose.unwrap(),done)
}
}

verus! {
// The admission future owns F after both failed scans. On the next poll
// after shutdown it must yield that same F and release the retry waker.
fn pending_until_shutdown<F,W>(queue:&mut Queue<W>,future:F,parent:W,replacement:W,
        initial:&Vec<Offer>,again:&Vec<Offer>,closed:&Vec<Offer>)
    ->(out:(BTreeMap<u64,W>,W,W,Poll<Result<F,SpawnError<F>>>))
    requires valid(*old(queue)),old(queue).next<u64::MAX,
        verdict(initial@)==Some(SpawnErrorKind::Full),
        verdict(again@)==Some(SpawnErrorKind::Full),
        forall|i:int|0<=i<closed.len() ==> #[trigger] closed@[i]==Offer::Closed,
    ensures valid(*final(queue)),final(queue).parked@==Map::<u64,W>::empty(),
        out.0@==old(queue).parked@,out.1==parent,out.2==replacement,
        out.3==Poll::Ready(Err(SpawnError{kind:SpawnErrorKind::Closed,future})),
{
    let ghost others=queue.parked@;
    let admission=begin_wait(queue,parent,future,initial,again);
    match admission {
        Admission::Waiting(id,held)=>{
            assert(queue.parked@.contains_key(id));
            assert(!others.contains_key(id));
            assert(queue.parked@.remove(id) =~= others);
            close_member(queue,id,replacement,held,closed)
        }
        Admission::Settled(_)=>{assert(false);unreachable!()},
    }
}
}

verus! {
struct Refresh<W> {wake:W,selected:bool,offers:Vec<Offer>}

// Return the precise old observer at either delivery or displacement.
fn refresh_oldest<W,F>(queue:&mut Queue<W>,id:u64,pending:&mut Option<F>,step:Refresh<W>)
    ->(old_observer:(W,bool))
    requires valid(*old(queue)),first(old(queue).parked@,Some(id)),old(pending).is_some(),
        verdict(step.offers@)==Some(SpawnErrorKind::Full),
    ensures valid(*final(queue)),first(final(queue).parked@,Some(id)),
        final(queue).next==old(queue).next,*final(pending)==*old(pending),
        old_observer==(old(queue).parked@[id],step.selected),
        final(queue).parked@==old(queue).parked@.insert(id,step.wake),
{
    let ghost initial=queue.parked@;
    let key=minimum(&queue.parked);
    assert(key==Some(id));
    let selected=forward(queue,step.selected,key);
    let mut ticket=Some(id);
    let displaced=register(queue,&mut ticket,step.wake);
    let scan=retry(pending,&step.offers);
    assert(scan==Poll::Pending);
    proof {
        assert(queue.parked@ =~= initial.insert(id,step.wake));
        assert forall|k:u64| #[trigger] queue.parked@.contains_key(k) implies id<=k by {
            if k!=id {assert(initial.contains_key(k));}
        }
    }
    match selected {
        Some((_,observer))=>{
            assert(displaced.is_none());
            (observer,true)
        }
        None=>(displaced.unwrap(),false),
    }
}

// The oldest scan is at the end of the input stack.
spec fn current<W>(initial:W,trace:Seq<Refresh<W>>,left:int)->W {
    if left==trace.len() {initial} else {trace[left].wake}
}
spec fn paid<W>(initial:W,trace:Seq<Refresh<W>>,events:Seq<(W,bool)>)->bool {
    forall|j:int| 0<=j<events.len() ==> #[trigger] events[j]==(
        current(initial,trace,trace.len()-j),trace[trace.len()-1-j].selected)
}

#[verifier::spinoff_prover]
fn retry_history<W,F>(queue:&mut Queue<W>,id:u64,pending:&mut Option<F>,mut steps:Vec<Refresh<W>>)
    ->(events:Vec<(W,bool)>)
    requires valid(*old(queue)),first(old(queue).parked@,Some(id)),old(pending).is_some(),
        forall|i:int|0<=i<steps.len() ==> verdict(steps@[i].offers@)==Some(SpawnErrorKind::Full),
    ensures valid(*final(queue)),first(final(queue).parked@,Some(id)),
        final(queue).next==old(queue).next,*final(pending)==*old(pending),
        events.len()==steps.len(),paid(old(queue).parked@[id],steps@,events@),
        final(queue).parked@==old(queue).parked@.insert(id,current(old(queue).parked@[id],steps@,0)),
{
    let ghost trace=steps@;
    let ghost m=queue.parked@;
    let mut events=Vec::new();
    proof {assert(m.insert(id,m[id]) =~= m);}
    while steps.len()>0
        invariant valid(*queue),first(queue.parked@,Some(id)),queue.next==old(queue).next,
            *pending==*old(pending),pending.is_some(),
            steps.len()+events.len()==trace.len(),trace.len()<=usize::MAX,
            forall|j:int|0<=j<steps.len() ==> steps@[j]==trace[j],
            forall|j:int|0<=j<trace.len() ==> verdict(trace[j].offers@)==Some(SpawnErrorKind::Full),
            paid(m[id],trace,events@),queue.parked@==m.insert(id,current(m[id],trace,steps.len() as int)),
        decreases steps.len(),
    {
        let step=steps.pop().unwrap();
        assert(step==trace[steps.len() as int]);
        let ghost prior=events@;
        let event=refresh_oldest(queue,id,pending,step);
        events.push(event);
        proof {
            assert(queue.parked@ =~= m.insert(id,step.wake));
            assert(events@[events.len()-1]==event);
            assert forall|j:int|0<=j<events.len() implies #[trigger] events@[j]==(
                    current(m[id],trace,trace.len()-j),trace[trace.len()-1-j].selected) by {
                if j<prior.len() {assert(events@[j]==prior[j]);}
                else {assert(j==prior.len());}
            }
        }
    }
    events
}
}

verus! {
// The displaced waker's destructor can detach the new registration and
// deliver it before submit returns. No map guard spans that callback.
#[verifier::spinoff_prover]
fn close_during_register<W,F>(queue:&mut Queue<W>,id:u64,wake:W,future:F,closed:&Vec<Offer>)
    ->(out:(W,W,BTreeMap<u64,W>,Poll<Result<F,SpawnError<F>>>))
    requires valid(*old(queue)),old(queue).parked@.contains_key(id),
        forall|i:int|0<=i<closed.len() ==> #[trigger] closed@[i]==Offer::Closed,
    ensures valid(*final(queue)),final(queue).parked@==Map::<u64,W>::empty(),
        final(queue).next==old(queue).next,
        out.0==old(queue).parked@[id],out.1==wake,out.2@==old(queue).parked@.remove(id),
        out.3==Poll::Ready(Err(SpawnError{kind:SpawnErrorKind::Closed,future})),
{
    let ghost previous=queue.parked@;
    let mut ticket=Some(id);
    let displaced=register(queue,&mut ticket,wake).unwrap();
    let mut batch=detach_cohort(queue);
    let ghost start=detached(batch@.dom());
    let delivered=yield_waker(&mut batch,id,Ghost(start));
    proof {
        assert(batch@ =~= previous.remove(id));
        if closed@.contains(Offer::Accepted) {
            let j=closed@.index_of(Offer::Accepted);
            assert(closed@[j]==Offer::Closed);
        }
        if closed@.contains(Offer::Full) {
            let j=closed@.index_of(Offer::Full);
            assert(closed@[j]==Offer::Closed);
        }
    }
    let mut pending=Some(future);
    let outcome=retry(&mut pending,closed);
    assert(pending.is_none());
    let (observer,due)=cancel(queue,ticket);
    assert(observer.is_none() && due);
    proof {assert(queue.parked@ =~= Map::<u64,W>::empty());}
    let next=forward(queue,due,None);
    assert(next.is_none());
    (displaced,delivered,batch,outcome)
}
}

verus! {
// The final register/fence pair belongs to the last retry. Earlier
// callbacks may have been retired through either selection or replacement.
#[verifier::spinoff_prover]
fn settle_oldest<W,F>(queue:&mut Queue<W>,id:u64,future:F,steps:Vec<Refresh<W>>,
        observed:usize,replacement:W,offers:&Vec<Offer>,Ghost(masks):Ghost<Seq<u8>>,
        Ghost(h):Ghost<Line<W>>)->(out:(Vec<(W,bool)>,W,W,Poll<Result<F,SpawnError<F>>>))
    requires valid(*old(queue)),first(old(queue).parked@,Some(id)),
        forall|i:int|0<=i<steps.len() ==> verdict(steps@[i].offers@)==Some(SpawnErrorKind::Full),
        offers@.contains(Offer::Accepted),
        fenced(h.pair),0<=h.pair.registered<h.updates.len(),0<=h.pair.seen_count<=h.tip<h.updates.len(),
        observed==h.updates[h.pair.seen_count].len(),h.updates[h.pair.registered].contains_key(id),
        h.updates[h.tip]==old(queue).parked@.insert(id,current(old(queue).parked@[id],steps@,0)),
        h.pair.registered<=h.tip ==> active(h.updates,h.edits,id,h.pair.registered,h.tip),
        !(exists|k:int|h.pair.registered<k<=h.tip && #[trigger] issued(h.updates,h.edits,id,k)),
        0<=h.pair.returned<masks.len(),0<=h.pair.seen_mask<masks.len(),
        masks[h.pair.returned]!=0,masks[h.pair.seen_mask]==0,!depleted(masks,h.pair.returned),
        forall|k:int|0<=k<masks.len() ==> #[trigger] masks[k]<128,
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        final(queue).parked@==old(queue).parked@.remove(id),
        out.0.len()==steps.len(),paid(old(queue).parked@[id],steps@,out.0@),
        out.1==current(old(queue).parked@[id],steps@,0),out.2==replacement,
        out.3==Poll::Ready(Ok(future)),
{
    let ghost original=queue.parked@;
    let mut pending=Some(future);
    let events=retry_history(queue,id,&mut pending,steps);
    let ghost waiting=queue.parked@;
    assert(waiting==h.updates[h.tip]);
    let choice=release_check(queue,observed,id,Ghost(h.updates),Ghost(h.edits),
        Ghost(masks),Ghost(h.pair),Ghost(h.tip));
    assert(choice.is_some());
    let (key,selected)=choice.unwrap();
    assert(waiting.contains_key(key));
    assert(key==id);
    let mut ticket=Some(id);
    let displaced=register(queue,&mut ticket,replacement);
    assert(displaced.is_none());
    let outcome=retry(&mut pending,offers);
    assert(pending.is_none());
    let (retired,due)=cancel(queue,ticket);
    assert(!due);
    assert(queue.parked@ =~= original.remove(id));
    (events,selected,retired.unwrap(),outcome)
}
}

verus! {
// Drop of the displaced observer releases capacity and waits for the
// replacement to be called. Ticket drop must relay even on success.
#[verifier::spinoff_prover]
fn selected_during_register<W,F>(queue:&mut Queue<W>,id:u64,replacement:W,
        future:F,offers:&Vec<Offer>,Ghost(next):Ghost<Option<u64>>)
        ->(out:(W,W,Poll<Result<F,SpawnError<F>>>,Option<(u64,W)>))
    requires valid(*old(queue)),first(old(queue).parked@,Some(id)),
        first(old(queue).parked@.remove(id),next),offers@.contains(Offer::Accepted),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        out.0==old(queue).parked@[id],out.1==replacement,
        out.2==Poll::Ready(Ok(future)),out.3.is_some()==next.is_some(),
        match next {
            Some(k)=>out.3==Some((k,old(queue).parked@[k]))
                && final(queue).parked@==old(queue).parked@.remove(id).remove(k),
            None=>final(queue).parked@==old(queue).parked@.remove(id),
        },
{
    let ghost old_map=queue.parked@;
    let mut ticket=Some(id);
    let displaced=register(queue,&mut ticket,replacement).unwrap();
    proof {
        assert(queue.parked@.contains_key(id));
        assert forall|k:u64| #[trigger] queue.parked@.contains_key(k) implies id<=k by {
            if k!=id {assert(old_map.contains_key(k));}
        }
        assert(first(queue.parked@,Some(id)));
    }
    let key=minimum(&queue.parked);
    assert(key==Some(id));
    let (_,selected)=forward(queue,true,key).unwrap();
    assert(queue.parked@ =~= old_map.remove(id));
    let mut pending=Some(future);
    let done=retry(&mut pending,offers);
    assert(pending.is_none());
    let (removed,due)=cancel(queue,ticket);
    assert(removed.is_none() && due);
    assert(queue.parked@ =~= old_map.remove(id));
    let head=minimum(&queue.parked);
    proof {
        assert(first(queue.parked@,next));
        if let Some(a)=head {
            assert(queue.parked@.contains_key(a));
            assert(next.is_some());
            let b=next.unwrap();
            assert(queue.parked@.contains_key(b));
            assert(a<=b && b<=a);
        } else if let Some(b)=next {
            assert(queue.parked@.contains_key(b));
        }
        assert(head==next);
    }
    let relay=forward(queue,due,head);
    (displaced,selected,done,relay)
}
}

verus! {
// The range iterator supplies its least key while the queue is locked.
// Callback reentry may change the map before the next such cut.
fn retry_release<W>(queue:&mut Queue<W>,mut failed:u64,limit:u64,key:Option<u64>,returned:bool)
    ->(out:(Option<(u64,W)>,Option<u64>))
    requires valid(*old(queue)),limit<=old(queue).next,
        successor(old(queue).parked@,failed,limit,key),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        effect(old(queue).parked@,final(queue).parked@,Edit::Fallback(failed,limit,key)),
        out.1==if returned {None} else {key},
        out.1.is_some() ==> failed<out.1.unwrap()<=limit && limit-out.1.unwrap()<limit-failed,
        match key {
            Some(id)=>out.0==Some((id,old(queue).parked@[id])),
            None=>out.0.is_none(),
        },
        forall|k:u64| (k<=failed || k>limit) && #[trigger] old(queue).parked@.contains_key(k) ==>
            final(queue).parked@.contains_key(k) &&
            final(queue).parked@[k]==old(queue).parked@[k],
{
    // FAILED_WAKE
}
}

verus! {
// The selected callback re-polls its own future and also creates a new
// waiter before unwinding. The fallback owes the original cohort only.
#[verifier::spinoff_prover]
fn reentrant_failure<W>(queue:&mut Queue<W>,failed:u64,replacement:W,newcomer:W,
        key:Option<u64>,returned:bool)->(out:(W,Option<(u64,W)>,Option<u64>))
    requires valid(*old(queue)),old(queue).next<u64::MAX,
        first(old(queue).parked@,Some(failed)),
        successor(old(queue).parked@,failed,old(queue).next,key),
    ensures valid(*final(queue)),final(queue).next==old(queue).next+1,
        out.0==old(queue).parked@[failed],
        final(queue).parked@.contains_key(failed),final(queue).parked@[failed]==replacement,
        final(queue).parked@.contains_key(final(queue).next),
        final(queue).parked@[final(queue).next]==newcomer,
        out.2==if returned {None} else {key},
        match key {
            Some(id)=>out.1==Some((id,old(queue).parked@[id])),
            None=>out.1.is_none(),
        },
{
    let ghost prior=queue.parked@;
    let limit=queue.next;
    let selected=forward(queue,true,Some(failed)).unwrap();
    let mut ticket=Some(failed);
    let retired=register(queue,&mut ticket,replacement);
    assert(retired.is_none());
    let mut fresh=None::<u64>;
    let unused=register(queue,&mut fresh,newcomer);
    assert(unused.is_none());
    proof {
        assert forall|k:u64| failed<k<=limit implies
            (#[trigger] queue.parked@.contains_key(k))==prior.contains_key(k) by {}
        match key {
            Some(id)=>{
                assert(queue.parked@.contains_key(id));
                assert(queue.parked@[id]==prior[id]);
                assert forall|k:u64| failed<k<=limit && #[trigger] queue.parked@.contains_key(k)
                    implies id<=k by {assert(prior.contains_key(k));}
            },
            None=>{
                assert forall|k:u64| failed<k<=limit implies !(#[trigger] queue.parked@.contains_key(k))
                    by {assert(!prior.contains_key(k));}
            }
        }
        assert(successor(queue.parked@,failed,limit,key));
    }
    let (wake,advance)=retry_release(queue,failed,limit,key,returned);
    (selected.1,wake,advance)
}
}

mod live {
// LIVE_PATH
use vstd::atomic::{PAtomicBool,PAtomicUsize,PermissionUsize,PermissionBool};

// Isolated return window. No other producer or drain intervenes.
// Require the production orderings at the macro boundary.
macro_rules! single_credit {
    ([$p:ident,$c:ident,$f:ident,$g:ident], pending.fetch_add($n:literal,Ordering::Release)) => {
        verus_exec_expr!($p.fetch_add_wrapping(Tracked(&mut $c),$n))
    };
    ([$p:ident,$c:ident,$f:ident,$g:ident], parked_full.swap($v:literal,Ordering::AcqRel)) => {
        verus_exec_expr!($f.swap(Tracked(&mut $g),$v))
    };
    ([$p:ident,$c:ident,$f:ident,$g:ident], parked_full.swap(false,Ordering::Release)) => {
        verus_exec_expr!($f.swap(Tracked(&mut $g),false))
    };
    ([$p:ident,$c:ident,$f:ident,$g:ident], pending.load(Ordering::Acquire)) => {
        verus_exec_expr!($p.load(Tracked(&$c)))
    };
    ([$p:ident,$c:ident,$f:ident,$g:ident], pending.swap($n:literal,Ordering::Acquire)) => {
        verus_exec_expr!($p.swap(Tracked(&mut $c),$n))
    };
}

verus! {
pub(crate) struct Posted {
    pending:PAtomicUsize,
    count:Tracked<PermissionUsize>,
}

impl Posted {
    pub(crate) closed spec fn ready(&self)->bool {
        self.pending.id()==self.count@.id() && self.count@.value()==1
    }

    pub(crate) fn drain(self,live:&mut usize)
        requires self.ready(),*old(live)>0,
        ensures *final(live)+1==*old(live),
    {
        let pending=self.pending;
        let Tracked(mut count)=self.count;
        drain_returns!(single_credit,[pending,count,flag,parked],live);
        assert(count.value()==0);
        drain_returns!(single_credit,[pending,count,flag,parked],live);
    }
}

pub(crate) fn post(armed:bool)->(out:(Posted,bool))
    ensures out.0.ready(),out.1==armed,
{
    let (pending,Tracked(mut count))=PAtomicUsize::new(0);
    let (flag,Tracked(mut parked))=PAtomicBool::new(armed);
    let wake=publish_return!(single_credit,[pending,count,flag,parked]);
    assert(count.value()==1 && !parked.value());
    (Posted{pending,count:Tracked(count)},wake)
}
}

// One closed shard with no further scan registrations. Keep both
// permissions between publications instead of recreating the gate.
verus! {
pub(crate) struct Closing {
    pending:PAtomicUsize,
    count:Tracked<PermissionUsize>,
    flag:PAtomicBool,
    parked:Tracked<PermissionBool>,
}

impl Closing {
    pub(crate) closed spec fn holds(&self,n:usize)->bool {
        &&& self.pending.id()==self.count@.id() && self.count@.value()==n
        &&& self.flag.id()==self.parked@.id()
    }
    pub(crate) closed spec fn armed(&self)->bool {
        self.parked@.value()
    }
    pub(crate) fn window(n:usize,armed:bool)->(out:Self)
        ensures out.holds(n),out.armed()==armed,
    {
        let (pending,count)=PAtomicUsize::new(n);
        let (flag,parked)=PAtomicBool::new(armed);
        Self{pending,count,flag,parked}
    }
    pub(crate) fn add(self,Ghost(n):Ghost<usize>)->(out:(Self,bool))
        requires self.holds(n),n<usize::MAX,
        ensures out.0.holds((n+1) as usize),!out.0.armed(),out.1==self.armed(),
    {
        let pending=self.pending;
        let flag=self.flag;
        let Tracked(mut count)=self.count;
        let Tracked(mut parked)=self.parked;
        let wake=publish_return!(single_credit,[pending,count,flag,parked]);
        assert(count.value()==n+1);
        (Self{pending,flag,count:Tracked(count),parked:Tracked(parked)},wake)
    }
    pub(crate) fn drain(self,live:&mut usize,Ghost(n):Ghost<usize>)->(out:Self)
        requires self.holds(n),n<=*old(live),
        ensures out.holds(0),out.armed()==self.armed(),*final(live)+n==*old(live),
    {
        let pending=self.pending;
        let Tracked(mut count)=self.count;
        drain_returns!(single_credit,[pending,count,flag,parked],live);
        Self{pending,count:Tracked(count),flag:self.flag,parked:self.parked}
    }
}

// Between adjacent serialized windows, the owner tries the real
// scan handshake with exclusive access to both words. A non-full
// inbox skips the drain and may retain a previously armed gate.
pub(crate) fn recheck(cell:Closing,live:&mut usize,cap:usize,Ghost(n):Ghost<usize>)->(out:(Closing,bool))
    requires cell.holds(n),n<=*old(live)<=cap,0<cap,
    ensures out.1==(*old(live)<cap || n>0),out.0.armed()==(cell.armed() || !out.1),
        if *old(live)==cap {out.0.holds(0) && *final(live)+n==*old(live)}
        else {out.0.holds(n) && *final(live)==*old(live)},
{
    let pending=cell.pending;
    let flag=cell.flag;
    let Tracked(mut count)=cell.count;
    let Tracked(mut parked)=cell.parked;
    let available=scan_returns!(single_credit,[pending,count,flag,parked],live,cap,
        drain_returns!(single_credit,[pending,count,flag,parked],live));
    (Closing{pending,flag,count:Tracked(count),parked:Tracked(parked)},available)
}

}

// Separate task, first dispatch, successful destruction. A u64 identity
// tags both the released reservation and the cancelled result. Returning
// the retirement token exposes its identity without modeling arbitrary Drop.
verus! {
pub(crate) fn aborted<F,O>(job:(bool,F,u64),observer:O,withdrawn:bool,
        pending:Closing,Ghost(prior_count):Ghost<usize>)
        ->(out:(F,u64,Option<O>,Option<O>,Closing,bool))
    requires pending.holds(prior_count),prior_count < usize::MAX,
    ensures out.0==job.1,out.1==job.2,out.4.holds((prior_count+1) as usize),
        !out.4.armed(),out.5==pending.armed(),
        if withdrawn {out.2==Some(observer) && out.3.is_none()}
        else {out.2.is_none() && out.3==Some(observer)},
{
    let mut worker=Some(None::<u64>);
    let mut slot=Slot::<Result<(),u64>,O>::Waiting(Some(observer));
    let mut payload=Some(job.1);
    let mut reservation=Some(job.2);
    let removed=if withdrawn {
        let (prior,old_slot)=withdraw_pair(&mut worker,&mut slot);
        assert(prior.is_none());
        match old_slot {
            Slot::Waiting(w)=>w,
            _=>{assert(false); None}
        }
    } else {
        let prior=disarm(&mut worker);
        assert(prior.is_none());
        None
    };
    let plan=worker_plan(&worker,false);
    assert(plan==Some(false));
    // SETTLE_CANCELLED
    assert(stale.is_none() && payload.is_none() && reservation.is_none());
    let callback=match signal {
        Ok(w)=>{assert(!withdrawn && slot==Slot::Finished(Err(job.2))); w},
        Err(value)=>{assert(withdrawn && value==Err(job.2)); None},
    };
    (retired,credit,removed,callback,posted,asked)
}
}
}
verus! {
struct Locked<F,W> {
    refusing:bool,closed:bool,live:usize,movable:usize,queue:Vec<(bool,F,u64)>,
    waiter:Option<W>,work:bool,idle:bool,
}

// One locked probe. The constructor pairs the returned handle with the
// queued job. Directory writes describe this lock holder's actions only.
fn locked_submit<F,W>(inbox:&mut Locked<F,W>,capacity:usize,returned:usize,
        movable:bool,directory:bool,future:F,join:u64)
        ->(out:(Result<u64,SpawnError<F>>,Option<W>))
    requires old(inbox).live<=capacity,old(inbox).queue.len()+returned<=old(inbox).live,
        old(inbox).movable<=old(inbox).queue.len(),movable ==> directory,
    ensures final(inbox).live<=capacity,final(inbox).queue.len()<=final(inbox).live,
        final(inbox).movable<=final(inbox).queue.len(),
        final(inbox).refusing==old(inbox).refusing,final(inbox).closed==old(inbox).closed,
        if old(inbox).refusing || old(inbox).closed {
            out==(Err(SpawnError{kind:SpawnErrorKind::Closed,future}),None) &&
            *final(inbox)==*old(inbox)
        } else if old(inbox).live==capacity+returned {
            out==(Err(SpawnError{kind:SpawnErrorKind::Full,future}),None) &&
            *final(inbox)==*old(inbox)
        } else {
            &&& out==(Ok(join),old(inbox).waiter)
            &&& final(inbox).queue@==old(inbox).queue@.push((movable,future,join))
            &&& final(inbox).waiter.is_none()
            &&& final(inbox).live+returned==old(inbox).live+1
            &&& final(inbox).movable==old(inbox).movable+(if movable {1int} else {0int})
            &&& final(inbox).work==(old(inbox).work || (movable && old(inbox).movable==0))
            &&& final(inbox).idle==(old(inbox).idle && (!directory || old(inbox).queue.len()>0))
        },
{
    // LOCKED_SUBMIT
}
}

// The pinned waiter's second probe runs after enrollment. A release
// that arrived since the first probe may fund exactly this admission.
verus! {
fn locked_retry<F,W>(inbox:&mut Locked<F,W>,capacity:usize,returned:usize,
        movable:bool,directory:bool,pending:&mut Option<F>,join:u64)
        ->(out:(Poll<Result<u64,SpawnError<F>>>,Option<W>))
    requires old(inbox).live<=capacity,old(inbox).queue.len()+returned<=old(inbox).live,
        old(inbox).movable<=old(inbox).queue.len(),movable ==> directory,old(pending).is_some(),
    ensures final(inbox).live<=capacity,final(inbox).queue.len()<=final(inbox).live,
        final(inbox).movable<=final(inbox).queue.len(),
        final(inbox).closed==old(inbox).closed,final(inbox).refusing==old(inbox).refusing,
        if old(inbox).refusing || old(inbox).closed {
            out==(Poll::Ready(Err(SpawnError{kind:SpawnErrorKind::Closed,future:old(pending).unwrap()})),None)
            && final(pending).is_none() && *final(inbox)==*old(inbox)
        } else if old(inbox).live==capacity+returned {
            out==(Poll::Pending,None) && *final(pending)==*old(pending) && *final(inbox)==*old(inbox)
        } else {
            &&& out==(Poll::Ready(Ok(join)),old(inbox).waiter)
            &&& final(pending).is_none()
            &&& final(inbox).queue@==old(inbox).queue@.push((movable,old(pending).unwrap(),join))
            &&& final(inbox).waiter.is_none()
            &&& final(inbox).live+returned==old(inbox).live+1
            &&& final(inbox).movable==old(inbox).movable+(if movable {1int} else {0int})
        },
{
    // LOCKED_RETRY
}
}

// Project the nonempty owner case. The queue guard is held up to the
// return cut. A local claim transfers the reservation without releasing it.
verus! {
fn locked_dispatch<F,W>(inbox:&mut Locked<F,W>,directory:bool,waiter:W,available:bool)
        ->(out:(Option<(bool,F,u64)>,bool,bool))
    requires 0<old(inbox).queue.len()<=old(inbox).live,
        old(inbox).movable<=old(inbox).queue.len(),
        if old(inbox).queue@[0].0 {directory && old(inbox).movable>0}
        else {old(inbox).movable<old(inbox).queue.len()},
    ensures final(inbox).live==old(inbox).live,final(inbox).queue.len()<=final(inbox).live,
        final(inbox).movable<=final(inbox).queue.len(),out.2==old(inbox).closed,
        final(inbox).closed==old(inbox).closed,final(inbox).refusing==old(inbox).refusing,
        if old(inbox).closed {
            out.0.is_none() && !out.1 && *final(inbox)==*old(inbox)
        } else {
            &&& final(inbox).waiter==if old(inbox).waiter.is_some() {old(inbox).waiter} else {Some(waiter)}
            &&& if !available {
                out.0.is_none() && !out.1 && final(inbox).queue@==old(inbox).queue@ &&
                final(inbox).movable==old(inbox).movable && final(inbox).work==old(inbox).work
            } else {
                &&& out.0==Some(old(inbox).queue@[0])
                &&& out.1==(old(inbox).queue.len()>1)
                &&& final(inbox).queue@==old(inbox).queue@.remove(0)
                &&& if old(inbox).queue@[0].0 {
                    final(inbox).movable+1==old(inbox).movable &&
                    final(inbox).work==(old(inbox).work && old(inbox).movable>1)
                } else {
                    final(inbox).movable==old(inbox).movable && final(inbox).work==old(inbox).work
                }
            }
        },
{
    // LOCKED_DISPATCH
}
}

// The sole active reservation was published between the failed probe
// and retry. With no intervening queue edits the next owner turn gets
// this exact job. The admission ticket can now unregister independently.
verus! {
fn pinned_turn<F,W,H>(queue:&mut Queue<W>,ticket:&mut Option<u64>,observer:W,
        inbox:&mut Locked<F,H>,pending:&mut Option<F>,join:u64,worker:H,directory:bool)
        ->(out:(Option<W>,Option<H>,Poll<Result<u64,SpawnError<F>>>,(bool,F,u64),Option<W>,bool))
    requires valid(*old(queue)),old(pending).is_some(),!old(inbox).closed,!old(inbox).refusing,
        old(inbox).queue.len()==0,old(inbox).movable==0,old(inbox).live==1,
        match *old(ticket) {
            None=>old(queue).next<u64::MAX,Some(k)=>0<k<=old(queue).next,
        },
    ensures valid(*final(queue)),final(ticket).is_none(),final(pending).is_none(),
        old(ticket).is_none() ==> final(queue).next==old(queue).next+1,
        out.1==old(inbox).waiter,out.2==Poll::Ready(Ok(join)),
        out.3==(false,old(pending).unwrap(),join),out.4==Some(observer),!out.5,
        final(inbox).live==1,final(inbox).queue.len()==0,final(inbox).movable==0,
        final(inbox).waiter==Some(worker),({
            let m=old(queue).parked@;
            let id=if old(ticket).is_some(){old(ticket).unwrap()} else {final(queue).next};
            &&& final(queue).parked@==m.remove(id)
            &&& out.0==if m.contains_key(id){Some(m[id])} else {None}
        }),
{
    let retired=register(queue,ticket,observer);
    let ghost id=ticket.unwrap();
    let (result,wake)=locked_retry(inbox,1,1,false,directory,pending,join);
    assert(inbox.queue.len()==1);
    let (received,more,stop)=locked_dispatch(inbox,directory,worker,true);
    let (displaced,relay)=cancel(queue,ticket.take());
    assert(queue.parked@ =~= old(queue).parked@.remove(id));
    (retired,wake,result,received.unwrap(),displaced,relay)
}
}

// A pinned admission, followed by cancellation before the first begin.
// The final lock holder drains the sole credit returned by destruction.
// The result observer and vacancy observer are distinct capabilities.
verus! {
fn cancelled_turn<F,W,H,O>(queue:&mut Queue<W>,observer:W,inbox:&mut Locked<F,H>,
        future:F,join:u64,worker:H,directory:bool,parent:O,withdrawn:bool)
        ->(out:(F,u64,Option<H>,W,Option<O>,Option<O>))
    requires valid(*old(queue)),old(queue).next<u64::MAX,!old(inbox).closed,!old(inbox).refusing,
        old(inbox).queue.len()==0,old(inbox).movable==0,old(inbox).live==1,
    ensures valid(*final(queue)),final(queue).parked@==old(queue).parked@,
        final(inbox).live==0,final(inbox).queue.len()==0,final(inbox).movable==0,
        final(inbox).waiter==Some(worker),out.0==future,out.1==join,
        out.2==old(inbox).waiter,out.3==observer,
        if withdrawn {out.4==Some(parent) && out.5.is_none()}
        else {out.4.is_none() && out.5==Some(parent)},
{
    let mut ticket=None;
    let mut pending=Some(future);
    let (_,wake,_,job,removed,_)=pinned_turn(queue,&mut ticket,observer,
        inbox,&mut pending,join,worker,directory);
    assert(!old(queue).parked@.contains_key(queue.next));
    assert(queue.parked@ =~= old(queue).parked@);
    let window=live::Closing::window(0,false);
    let (retired,credit,discarded,signal,posted,asked)=live::aborted(job,parent,withdrawn,window,Ghost(0));
    assert(!asked);
    let empty=posted.drain(&mut inbox.live,Ghost(1));
    assert(empty.holds(0));
    (retired,credit,wake,removed.unwrap(),discarded,signal)
}
}

// Exact waiting snapshots and returning callbacks. The posted credit
// remains live until the following lock holder drains it.
verus! {
spec fn served<W>(before:Map<u64,W>,after:Map<u64,W>,head:Option<u64>,out:Option<(u64,W)>)->bool {
    match head {
        Some(id)=>out==Some((id,before[id])) && after==before.remove(id),
        None=>out.is_none() && after==before,
    }
}

fn release_window<H,W>(live:&mut usize,armed:bool,waiter_slot:&mut Option<H>,
        any:&mut Queue<W>,local:&mut Queue<W>,any_head:Option<u64>,local_head:Option<u64>)
        ->(out:(Option<H>,Option<(u64,W)>,Option<(u64,W)>))
    requires *old(live)>0,valid(*old(any)),valid(*old(local)),
        first(old(any).parked@,any_head),first(old(local).parked@,local_head),
    ensures *final(live)+1==*old(live),valid(*final(any)),valid(*final(local)),
        if armed {out.0==*old(waiter_slot) && final(waiter_slot).is_none()}
        else {out.0.is_none() && *final(waiter_slot)==*old(waiter_slot)},
        served(old(any).parked@,final(any).parked@,any_head,out.1),
        served(old(local).parked@,final(local).parked@,local_head,out.2),
{
    // CREDIT_RELEASE
    credit.drain(live);
    (owner,general,pinned)
}
}

// A selected cancellation calls wake_oldest. Dropping the cancelled future
// may immediately fill that slot. A failed retry must preserve the payload
// and the old ticket until the replacement returns its credit.
verus! {
#[verifier::spinoff_prover]
fn forwarded_refill<F,W,H>(queue:&mut Queue<W>,chosen:u64,id:u64,
        inbox:&mut Locked<F,H>,cap:usize,directory:bool,worker:H,
        replacement:F,other:u64,pending:&mut Option<F>,join:u64,again:W,last:W)
        ->(out:(W,Option<H>,(bool,F,u64),W,Option<H>,W))
    requires valid(*old(queue)),!old(queue).parked@.contains_key(chosen),
        first(old(queue).parked@,Some(id)),chosen < id,
        !old(inbox).closed,!old(inbox).refusing,old(inbox).live+1==cap,
        old(inbox).queue.len()==0,old(inbox).movable==0,old(pending).is_some(),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        final(queue).parked@==old(queue).parked@.remove(id),final(pending).is_none(),
        out==(old(queue).parked@[id],old(inbox).waiter,(false,replacement,other),again,Some(worker),last),
        final(inbox).live==cap,final(inbox).queue.len()==1,
        final(inbox).queue@[0]==(false,old(pending).unwrap(),join),
{
    let ghost initial=queue.parked@;
    let (_,due)=cancel(queue,Some(chosen));
    assert(queue.parked@ =~= initial);
    let key=minimum(&queue.parked);
    assert(key==Some(id));
    let (_,first_wake)=forward(queue,due,key).unwrap();
    let (installed,notice)=locked_submit(inbox,cap,0,false,directory,replacement,other);
    assert(installed==Ok(other));
    let mut ticket=Some(id);
    let retired=register(queue,&mut ticket,again);
    assert(retired.is_none());
    let (full,empty)=locked_retry(inbox,cap,0,false,directory,pending,join);
    assert(full==Poll::Pending && empty.is_none());
    assert(*pending==*old(pending));
    let (claimed,more,stopped)=locked_dispatch(inbox,directory,worker,true);
    assert(claimed==Some((false,replacement,other)));
    assert(!more && !stopped && inbox.queue.len()==0);
    assert(queue.parked@ =~= initial.insert(id,again));
    assert forall|k:u64| #[trigger] queue.parked@.contains_key(k) implies id<=k by {
        if k!=id {assert(initial.contains_key(k));}
    }
    let next=minimum(&queue.parked);
    assert(next==Some(id));
    let (_,second_wake)=forward(queue,true,next).unwrap();
    let displaced=register(queue,&mut ticket,last);
    assert(displaced.is_none());
    let (accepted,ready)=locked_retry(inbox,cap,1,false,directory,pending,join);
    assert(accepted==Poll::Ready(Ok(join)));
    let (removed,relay)=cancel(queue,ticket.take());
    assert(!relay);
    assert(queue.parked@ =~= initial.remove(id));
    (first_wake,notice,claimed.unwrap(),second_wake,ready,removed.unwrap())
}
}

// Each failed callback synchronously re-registers its own ticket. A
// frozen ceiling prevents the retry loop from revisiting those routes.
// The range minima and the first normal callback are supplied as inputs.
verus! {
spec fn cursor<W>(start:u64,turns:Seq<(u64,W)>,n:int)->u64 {
    if n==0 {start} else {turns[n-1].0}
}

spec fn fresh_tail<W>(initial:Map<u64,W>,now:Map<u64,W>,after:u64)->bool {
    &&& now.dom()==initial.dom()
    &&& forall|k:u64| after<k && #[trigger] initial.contains_key(k) ==> now[k]==initial[k]
}

proof fn same_minimum<W>(initial:Map<u64,W>,now:Map<u64,W>,after:u64,limit:u64,key:Option<u64>)
    requires fresh_tail(initial,now,after),successor(initial,after,limit,key),
    ensures successor(now,after,limit,key),
        key.is_some() ==> now[key.unwrap()]==initial[key.unwrap()],
{
    match key {
        Some(id)=>{
            assert(now.contains_key(id));
            assert forall|k:u64| after<k<=limit && #[trigger] now.contains_key(k)
                implies id<=k by {assert(initial.contains_key(k));}
        },
        None=>{
            assert forall|k:u64| after<k<=limit implies !(#[trigger] now.contains_key(k))
                by {assert(!initial.contains_key(k));}
        }
    }
}

spec fn failed_route<W>(initial:Map<u64,W>,start:u64,limit:u64,turns:Seq<(u64,W)>,i:int)->bool {
    successor(initial,cursor(start,turns,i),limit,Some(turns[i].0))
}

spec fn rearmed<W>(initial:Map<u64,W>,now:Map<u64,W>,turns:Seq<(u64,W)>,calls:Seq<W>)->bool {
    forall|i:int|0<=i<turns.len() ==> #[trigger] calls[i]==initial[turns[i].0]
        && now.contains_key(turns[i].0) && now[turns[i].0]==turns[i].1
}

#[verifier::spinoff_prover]
fn failed_cohort<W>(queue:&mut Queue<W>,start:u64,limit:u64,turns:Vec<(u64,W)>,last:Option<u64>)
        ->(out:(Vec<W>,Option<(u64,W)>))
    requires valid(*old(queue)),start<=limit<=old(queue).next,
        forall|i:int|0<=i<turns.len() ==> #[trigger] failed_route(old(queue).parked@,start,limit,turns@,i),
        ({
            let end=cursor(start,turns@,turns.len() as int);
            if end==limit {last.is_none()} else {successor(old(queue).parked@,end,limit,last)}
        }),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        out.0.len()==turns.len(),out.0.len()<=limit-start,
        rearmed(old(queue).parked@,final(queue).parked@,turns@,out.0@),
        match last {
            Some(id)=>out.1==Some((id,old(queue).parked@[id])) && !final(queue).parked@.contains_key(id),
            None=>out.1.is_none(),
        },
{
    let ghost initial=queue.parked@;
    let mut log=Vec::<W>::new();
    let mut failed=start;
    for turn in it: turns
        invariant
            it.seq()==turns@,it.index()==log.len(),valid(*queue),queue.next==old(queue).next,
            initial==old(queue).parked@,failed==cursor(start,turns@,log.len() as int),
            start+log.len()<=failed<=limit<=queue.next,
            fresh_tail(initial,queue.parked@,failed),
            ({
                let end=cursor(start,turns@,turns.len() as int);
                if end==limit {last.is_none()} else {successor(initial,end,limit,last)}
            }),
            forall|i:int|0<=i<turns.len() ==> #[trigger] failed_route(initial,start,limit,turns@,i),
            forall|i:int|0<=i<log.len() ==> #[trigger] log@[i]==initial[turns@[i].0]
                && queue.parked@.contains_key(turns@[i].0) && turns@[i].0<=failed
                && queue.parked@[turns@[i].0]==turns@[i].1,
    {
        let ghost n=log.len() as int;
        let ghost prior=log@;
        let ghost before=queue.parked@;
        let ghost previous=failed;
        assert(turn==turns@[n]);
        proof {
            assert(failed_route(initial,start,limit,turns@,n));
            same_minimum(initial,before,failed,limit,Some(turn.0));
        }
        let (selected,resume)=retry_release(queue,failed,limit,Some(turn.0),false);
        failed=resume.unwrap();
        let mut ticket=Some(failed);
        let replaced=register(queue,&mut ticket,turn.1);
        assert(replaced.is_none());
        log.push(selected.unwrap().1);
        proof {
            assert(queue.parked@.dom() =~= before.dom());
            assert forall|k:u64| failed<k && #[trigger] initial.contains_key(k)
                implies queue.parked@[k]==initial[k] by {
                assert(previous<k && before[k]==initial[k]);
            }
            assert forall|i:int|0<=i<log.len() implies #[trigger] log@[i]==initial[turns@[i].0]
                && queue.parked@.contains_key(turns@[i].0) && turns@[i].0<=failed
                && queue.parked@[turns@[i].0]==turns@[i].1 by {
                if i<n {
                    assert(log@[i]==prior[i]);
                    assert(turns@[i].0<=previous);
                } else {assert(i==n);}
            }
        }
    }
    let ghost before=queue.parked@;
    let selected=if failed<limit {
        proof {same_minimum(initial,before,failed,limit,last);}
        let (found,resume)=retry_release(queue,failed,limit,last,true);
        assert(resume.is_none());
        found
    } else {assert(last.is_none());None};
    assert forall|i:int|0<=i<turns.len() implies #[trigger] log@[i]==initial[turns@[i].0]
        && queue.parked@.contains_key(turns@[i].0)
        && queue.parked@[turns@[i].0]==turns@[i].1 by {
        assert(i<log.len());
        assert(log@[i]==initial[turns@[i].0]);
        assert(turns@[i].0<=failed);
        assert(before.contains_key(turns@[i].0));
    }
    assert(rearmed(initial,queue.parked@,turns@,log@));
    (log,selected)
}
}

// The mutex scheduler publishes returned reservations as a count. Only
// the distinction between zero and nonzero is needed by the fence proof.
verus! {
spec fn visible_returns(posted:Seq<usize>)->Seq<u8> {
    Seq::new(posted.len(),|i:int|if posted[i]==0 {0u8} else {1u8})
}

spec fn drained_after(posted:Seq<usize>,p:Pair)->bool {
    exists|i:int|p.returned<i<posted.len() && #[trigger] posted[i]==0
}

#[verifier::spinoff_prover]
fn locked_scan<F,W,H>(queue:&mut Queue<W>,inbox:&mut Locked<F,H>,capacity:usize,
        returned:usize,directory:bool,pending:&mut Option<F>,join:u64,observed:usize,id:u64,
        Ghost(h):Ghost<Line<W>>,Ghost(posted):Ghost<Seq<usize>>)
        ->(out:(Poll<Result<u64,SpawnError<F>>>,Option<H>,Option<(u64,W)>))
    requires old(inbox).live<=capacity,old(inbox).queue.len()+returned<=old(inbox).live,
        old(inbox).movable<=old(inbox).queue.len(),old(pending).is_some(),
        valid(*old(queue)),fenced(h.pair),
        0<=h.pair.registered<h.updates.len(),0<=h.pair.seen_count<=h.tip<h.updates.len(),
        observed==h.updates[h.pair.seen_count].len(),h.updates[h.pair.registered].contains_key(id),
        old(queue).parked@==h.updates[h.tip],
        h.pair.registered<=h.tip ==> active(h.updates,h.edits,id,h.pair.registered,h.tip),
        0<=h.pair.returned<posted.len(),0<=h.pair.seen_mask<posted.len(),
        posted[h.pair.returned]>0,returned==posted[h.pair.seen_mask],
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        match out.0 {
            Poll::Pending=>{
                &&& returned==0 && *final(pending)==*old(pending) && *final(inbox)==*old(inbox)
                &&& out.1.is_none()
                &&& drained_after(posted,h.pair) || offered_line(h,id,out.2)
            },
            Poll::Ready(Ok(token))=>{
                &&& token==join && final(pending).is_none() && out.1==old(inbox).waiter
                &&& final(inbox).queue@==old(inbox).queue@.push((false,old(pending).unwrap(),join))
                &&& out.2.is_none() && *final(queue)==*old(queue)
            },
            Poll::Ready(Err(e))=>{
                &&& e==(SpawnError{kind:SpawnErrorKind::Closed,future:old(pending).unwrap()})
                &&& final(pending).is_none() && *final(inbox)==*old(inbox)
                &&& out.1.is_none() && out.2.is_none() && *final(queue)==*old(queue)
            },
        },
{
    let (result,wake)=locked_retry(inbox,capacity,returned,false,directory,pending,join);
    let signal=match result {
        Poll::Pending=>{
            assert(returned==0);
            let ghost bits=visible_returns(posted);
            assert(bits[h.pair.returned]!=0 && bits[h.pair.seen_mask]==0);
            assert forall|i:int|0<=i<bits.len() implies #[trigger] bits[i]<128 by {
                assert(bits[i]==if posted[i]==0 {0u8} else {1u8});
            }
            let picked=release_check(queue,observed,id,Ghost(h.updates),Ghost(h.edits),
                Ghost(bits),Ghost(h.pair),Ghost(h.tip));
            proof {
                if depleted(bits,h.pair.returned) {
                    let i=choose|i:int|h.pair.returned<i<bits.len() && #[trigger] bits[i]==0;
                    assert(posted[i]==0);
                    assert(drained_after(posted,h.pair));
                } else {assert(offered_line(h,id,picked));}
            }
            picked
        },
        Poll::Ready(_)=>None,
    };
    (result,wake,signal)
}
}
