#![feature(allocator_ext, proc_macro_hygiene)]
use vstd::{prelude::*, multiset::Multiset};
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "../src/publication.rs"]
mod publication;
use publication::Queued;
#[path = "../src/runtime/queue.rs"]
mod queue;
use queue::{Queue, one};
fn main() {}

verus! {
broadcast use vstd::multiset::group_multiset_axioms;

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

fn transfer<T,R>(from:&mut Queue<T,R>, to:&mut Queue<T,R>, worker:usize, most:usize, half:bool)
    requires old(from).size() <= usize::MAX,
    ensures final(from).bag().add(final(to).bag()) =~= old(from).bag().add(old(to).bag()),
        final(from).fixed() == old(from).fixed(),
{
    let taken = if half { from.take_half(most) } else { from.take(most) };
    to.haul(worker, taken).by_itself();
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
