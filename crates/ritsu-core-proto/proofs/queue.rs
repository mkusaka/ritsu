#![feature(allocator_ext, proc_macro_hygiene)]
use vstd::{prelude::*, multiset::Multiset};
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "../../ritsu/src/core/publication.rs"]
mod publication;
use publication::Queued;
#[path = "../src/runtime/queue.rs"]
mod queue;
use queue::{Queue, one};
use std::collections::VecDeque;
fn main() {}

verus! {
broadcast use vstd::multiset::group_multiset_axioms;

// Base case: the very first removal returns the supplied value, not just some value.
fn round_trip<T>(task:T, pinned:bool, woken:bool) -> (out:T)
    ensures out == task,
{
    let mut q = Queue::new(());
    let _mark = q.enqueue(0,task,pinned,woken);
    let ghost sent = q.bag();
    let y = q.pop().unwrap();
    assert(q.bag().add(one(Some(y))).count(y) == sent.count(y));
    assert(sent.count(y) == Multiset::<T>::empty().insert(task).count(y));
    y
}

// The owner of a hand is chosen by the pop, not by a premise. Frame all
// other queues, groups and hands. Until the hand republishes the candidate,
// no transfer of the remaining bag can make a second pop of it possible.
fn acquire<T,R>(q:&mut Queue<T,R>, Ghost(rest):Ghost<Multiset<T>>, Ghost(t):Ghost<T>)
    -> (r:Option<T>)
    requires old(q).bag().add(rest).count(t) == 1,
    ensures final(q).bag().add(rest).count(t) == if r == Some(t) { 0nat } else { 1nat },
        r == Some(t) ==> final(q).bag().count(t) == 0 && rest.count(t) == 0,
{
    let r = q.pop();
    assert(q.bag().count(t) + one(r).count(t) == old(q).bag().count(t));
    r
}

fn no_replay<T,R>(q:&mut Queue<T,R>, Ghost(rest):Ghost<Multiset<T>>, Ghost(held):Ghost<T>)
    -> (r:Option<T>)
    requires old(q).bag().add(rest).count(held) == 0,
    ensures r != Some(held), final(q).bag().add(rest).count(held) == 0,
{
    let r = q.pop();
    assert(q.bag().count(held) + one(r).count(held) == old(q).bag().count(held));
    r
}

// Induction over a runnable's lifetime. Pick any two queues, one local
// pinned deque, group and hand at each step; all other locations and all
// completed occurrences are the frame. A new wake is a new occurrence.
enum Move { Push(bool,bool), Pin, Retry(bool), Steal(usize), Level(usize), Drain(usize),
            Collect(usize,bool), Deliver, Handoff, Pop, Unpin, Retire(usize), Finish }

spec fn inventory<T,R>(a:&Queue<T,R>, b:&Queue<T,R>, pins:&VecDeque<T>, group:&Vec<T>,
                       hand:Option<T>) -> Multiset<T> {
    a.bag().add(b.bag()).add(pins@.to_multiset()).add(group@.to_multiset()).add(one(hand))
}

// out.0 stays in hand; out.1 crosses the poll or retirement boundary
// and joins the frame permanently. No transition can retrieve it again.
fn lifetime<T,R>(a:&mut Queue<T,R>, b:&mut Queue<T,R>, pins:&mut VecDeque<T>, group:&mut Vec<T>,
    hand:Option<T>, action:Move, i:usize, j:usize, Ghost(frame):Ghost<Multiset<T>>, Ghost(t):Ghost<T>)
    -> (out:(Option<T>,Option<T>,Option<Queued>))
    requires old(a).size() <= usize::MAX,
        inventory(old(a),old(b),old(pins),old(group),hand).add(frame).count(t) == 1,
    ensures inventory(final(a),final(b),final(pins),final(group),out.0).add(one(out.1))
            =~= inventory(old(a),old(b),old(pins),old(group),hand),
        inventory(final(a),final(b),final(pins),final(group),out.0).add(frame.add(one(out.1))).count(t) == 1,
        frame.count(t) == 1 ==> out.1 != Some(t) && out.0 != Some(t),
        out.1 == Some(t) ==> inventory(final(a),final(b),final(pins),final(group),out.0).count(t) == 0,
{
    let ghost before = inventory(a,b,pins,group,hand);
    let out = match (action,hand) {
        (Move::Push(pinned,woken),Some(x)) => (None,None,Some(a.enqueue(i,x,pinned,woken))),
        (Move::Pin,Some(x)) => { queue::push_pinned(pins,x); (None,None,None) },
        (Move::Retry(pinned),Some(x)) => match retry(a,b,i,j,x,pinned) {
            Ok(mark) => (None,None,Some(mark)), Err(back) => (Some(back),None,None),
        },
        (Move::Steal(n),h) => { transfer(a,b,j,n,true); (h,None,None) },
        (Move::Level(n),h) => { transfer(a,b,j,n,false); (h,None,None) },
        // Release the victim lock. The vector may stay in flight across other moves.
        (Move::Collect(n,half),h) if group.len() == 0 => {
            proof { group@.to_multiset_ensures(); }
            assert(group@.to_multiset() =~= Multiset::empty());
            let count = if half { a.half(n) } else { n };
            a.take_into(count, group);
            (h,None,None)
        },
        (Move::Deliver,h) => {
            let mark = b.keep(j,group);
            proof { group@.to_multiset_ensures(); }
            assert(group@.to_multiset() =~= Multiset::empty());
            (h,None,Some(mark))
        },
        (Move::Drain(n),h) => { a.surplus(group,n); (h,None,None) },
        (Move::Handoff,h) => {
            let mark = hand_or_keep(a,b,i,j,group);
            proof { group@.to_multiset_ensures(); }
            assert(group@.to_multiset() =~= Multiset::empty());
            (h,None,mark)
        },
        (Move::Pop,None) => (a.pop(),None,None),
        (Move::Unpin,None) => (queue::pop_front(pins),None,None),
        (Move::Retire(live),h) => {
            let local = queue::pop_front(pins);
            let (next,_) = a.retire_one(local,live);
            assert forall|x:T| #[trigger] a.bag().add(pins@.to_multiset()).add(one(next)).count(x)
                == old(a).bag().add(old(pins)@.to_multiset()).count(x) by {
                assert(a.bag().add(one(next)).count(x) == old(a).bag().count(x) + one(local).count(x));
                assert(pins@.to_multiset().add(one(local)).count(x) == old(pins)@.to_multiset().count(x));
            }
            (h,next,None)
        },
        (Move::Finish,h) => (None,h,None),
        (_,h) => (h,None,None),
    };
    let ghost after = inventory(a,b,pins,group,out.0).add(one(out.1));
    assert forall|x:T| #[trigger] after.count(x) == before.count(x) by {
        let qa = old(a).bag(); let qb = old(b).bag(); let g = old(group)@.to_multiset();
        assert(a.bag().add(b.bag()).add(one(out.0)).count(x) == a.bag().count(x) + b.bag().count(x) + one(out.0).count(x));
        assert(qb.add(g).count(x) == qb.count(x) + g.count(x));
        assert(qa.add(old(pins)@.to_multiset()).count(x) == qa.count(x) + old(pins)@.to_multiset().count(x));
        assert(a.bag().add(pins@.to_multiset()).add(one(out.1)).count(x) == a.bag().count(x) + pins@.to_multiset().count(x) + one(out.1).count(x));
        assert(qa.add(qb).add(g).count(x) == qa.count(x) + qb.count(x) + g.count(x));
        assert(qa.add(g).count(x) == qa.count(x) + g.count(x));
        assert(a.bag().add(group@.to_multiset()).count(x) == a.bag().count(x) + group@.to_multiset().count(x));
        assert(a.bag().add(one(out.0)).count(x) == a.bag().count(x) + one(out.0).count(x));
        assert(pins@.to_multiset().add(one(out.0)).count(x) == pins@.to_multiset().count(x) + one(out.0).count(x));
        if hand is Some {
            assert(qa.add(qb).insert(hand->0).count(x) == qa.count(x)+qb.count(x)+one(hand).count(x));
        }
    }
    assert(after =~= before);
    assert(inventory(a,b,pins,group,out.0).count(t) + one(out.1).count(t) == before.count(t));
    out
}

fn transfer<T,R>(from:&mut Queue<T,R>, to:&mut Queue<T,R>, worker:usize, most:usize, half:bool)
    requires old(from).size() <= usize::MAX,
    ensures final(from).bag().add(final(to).bag()) =~= old(from).bag().add(old(to).bag()),
        final(from).fixed() == old(from).fixed(),
{
    if half {
        let mut taken = Vec::new();
        from.take_into(from.half(most), &mut taken);
        to.keep(worker, &mut taken).by_itself();
    } else {
        to.haul(worker, from.take(most)).by_itself();
    }
}

fn hand_or_keep<T,R>(own:&mut Queue<T,R>, peer:&mut Queue<T,R>, me:usize, other:usize,
                     group:&mut Vec<T>) -> (out:Option<Queued>)
    ensures final(group)@.len() == 0,
        final(own).bag().add(final(peer).bag()) =~= old(own).bag().add(old(peer).bag()).add(old(group)@.to_multiset()),
        out is Some ==> out->0.target() == other,
        old(peer).closed ==> *final(peer) == *old(peer) && out is None,
{
    if group.is_empty() {
        assert(group@ =~= Seq::<T>::empty());
        proof { group@.to_multiset_ensures(); }
        assert(group@.to_multiset() =~= Multiset::empty());
        return None;
    }
    if let Some(mark) = peer.hand(other, group) { return Some(mark); }
    own.keep(me, group).by_itself();
    None
}

fn retry<T,R>(a:&mut Queue<T,R>, b:&mut Queue<T,R>, i:usize, j:usize, task:T, pinned:bool)
    -> (r:Result<Queued,T>)
    ensures final(a).bag().add(final(b).bag()).add(if r is Err { one(Some(r->Err_0)) } else { one(None) })
        =~= old(a).bag().add(old(b).bag()).insert(task),
        r is Err ==> old(a).closed && old(b).closed && r->Err_0 == task,
        r is Ok ==> r->Ok_0.target() == if old(a).closed { j } else { i },
{
    match a.give(i,task,pinned) {
        Ok(mark) => Ok(mark),
        Err(back) => b.give(j,back,pinned),
    }
}
}
