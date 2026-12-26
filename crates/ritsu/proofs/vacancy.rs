// scripts/vacancy-proof.py supplies the production map edits, the
// retry branch, and the error accessors.
#![allow(dead_code)]
use vstd::prelude::*;
use vstd::std_specs::btree::*;
use std::collections::BTreeMap;
use std::task::Poll;
fn main() {}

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
        &&& final(queue).parked@==m.insert(id,waker)
        &&& old_wake==if m.contains_key(id) {Some(m[id])} else {None}
    }),
{
    // REGISTER
}

// The bool is a pending call to wake_oldest. There is no requirement
// that the next queue is still the one observed during withdrawal.
fn cancel<W>(queue:&mut Queue<W>,ticket:Option<u64>)->(out:(Option<W>,bool))
    requires valid(*old(queue)),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,match ticket {
        None=>out==(None,false) && final(queue).parked@==old(queue).parked@,
        Some(k)=>{
            let m=old(queue).parked@;
            &&& final(queue).parked@==m.remove(k)
            &&& out==if m.contains_key(k) {(Some(m[k]),false)} else {(None,true)}
        }
    },
{
    // CANCEL
}

spec fn first<W>(m:Map<u64,W>,key:Option<u64>)->bool {
    match key {
        Some(k)=>m.contains_key(k) && forall|j:u64| #[trigger] m.contains_key(j) ==> k<=j,
        None=>m==Map::<u64,W>::empty(),
    }
}

// Project std pop_first to the minimum key and its removal, both
// under the same lock. The key ordering is a standard library premise.
fn forward<W>(queue:&mut Queue<W>,due:bool,key:Option<u64>)->(out:Option<(u64,W)>)
    requires valid(*old(queue)),first(old(queue).parked@,key),
    ensures valid(*final(queue)),final(queue).next==old(queue).next,
        out.is_some()==(due && key.is_some()),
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
        out@==old(queue).parked@,final(queue).parked@==Map::<u64,W>::empty(),
{
    let mut detached=BTreeMap::new();
    std::mem::swap(&mut queue.parked,&mut detached);
    detached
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

// Ok holds the new runtime owner's F, rather than
// the handle it gives the caller. No attempt can inspect or clone F.
fn submit<F>(future:F,kind:Option<SpawnErrorKind>)->(out:Result<F,SpawnError<F>>)
    ensures out==if kind.is_some() {Err(SpawnError{kind:kind.unwrap(),future})} else {Ok(future)},
{
    match kind { Some(kind)=>Err(SpawnError{kind,future}),None=>Ok(future) }
}

fn retry<F>(future:&mut Option<F>,kind:Option<SpawnErrorKind>)->(out:Poll<Result<F,SpawnError<F>>>)
    requires old(future).is_some(),
    ensures match kind {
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
        future:&mut Option<F>,kind:Option<SpawnErrorKind>)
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
            &&& match kind {
                Some(SpawnErrorKind::Full)=>out.1==Poll::Pending && *final(future)==*old(future),
                Some(k)=>out.1==Poll::Ready(Err(SpawnError{kind:k,future:old(future).unwrap()}))
                    && final(future).is_none(),
                None=>out.1==Poll::Ready(Ok(old(future).unwrap())) && final(future).is_none(),
            }
        }),
{
    let old=register(queue,ticket,wake);
    let waiting=queue.parked.len();
    let result=retry(future,kind);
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
