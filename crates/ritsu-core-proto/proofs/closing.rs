// One queue lock at a time. See docs/task-core-shutdown.md for the refinement gaps.
#![feature(proc_macro_hygiene)]
#![allow(dead_code)]
use std::collections::BTreeMap;
use vstd::prelude::*;
use vstd::std_specs::btree::*;
#[path = "slab.rs"]
mod storage;
use storage::Slab;

verus! {
// One SeqCst RMW in the phase order, including concurrent lower raises.
struct PhaseCell { value: u8 }
type PhaseWord<'a> = PhaseCell;
enum Order { SeqCst }
use Order::SeqCst;
impl PhaseCell {
    fn fetch_max(&mut self, to:u8, _:Order)
        ensures final(self).value == if old(self).value < to { to } else { old(self).value },
    { if self.value < to { self.value = to; } }
}

pub(crate) struct Waker { id: u64 }
pub(crate) struct Waiting {
    pub(crate) next: u64,
    pub(crate) wakers: BTreeMap<u64, Waker>,
}
impl Waiting {
    pub(crate) closed spec fn registered(&self) -> bool {
        exists|n:u64| self.wakers@.contains_key(n)
    }
    pub(crate) fn pay(&mut self) -> (out:Ghost<Map<u64,Waker>>)
        requires old(self).valid(),
        ensures final(self).valid(), !final(self).registered(), out@ == old(self).wakers@,
    {
        let batch = self.detach();
        Ghost(batch@)
    }
    pub(crate) closed spec fn valid(&self) -> bool {
        btree_map_wf(&self.wakers) &&
            forall|k: u64| #[trigger] self.wakers@.contains_key(k) ==> 0 < k <= self.next
    }
}

// One poll reads each index at most once. The vector describes the answers
// in that poll, not a snapshot across locks or a promise about later polls.
pub(crate) trait Rolls {
    spec fn reads(&self) -> Vec<bool>;
    // The same for the numbers that E4 reads.
    spec fn sizes(&self) -> Vec<usize>;
    fn count(&self) -> (n: usize)
        ensures n == self.reads()@.len(), n == self.sizes()@.len();
    fn numbers(&self) -> (v: &Vec<usize>)
        ensures *v == self.sizes();
    fn answers(&self) -> (v: &Vec<bool>)
        ensures *v == self.reads();
}

fn observed<D: Rolls>(rolls: &D, at: usize) -> (done: bool)
    requires at < rolls.reads()@.len(),
    ensures done == rolls.reads()@[at as int],
{
    rolls.answers()[at]
}

fn listed<D: Rolls>(rolls: &D, at: usize) -> (left: usize)
    requires at < rolls.sizes()@.len(),
    ensures left == rolls.sizes()@[at as int],
{
    rolls.numbers()[at]
}

#[derive(PartialEq, Eq, Structural)]
pub enum Kind { Task, Sweep }
pub struct Toll(pub bool);
pub struct Roll<T> {
    // Verus needs public fields in the shared contracts; Slab stays crate-private.
    #[allow(private_interfaces)]
    pub live: Slab<T>,
    pub left: usize,
    pub refusing: bool,
    pub ending: bool,
    pub pinned_gone: bool,
}

pub(crate) closed spec fn occupied<T>(s: &Slab<T>, n:nat) -> nat
    decreases n,
{
    if n == 0 { 0 } else {
        occupied(s,(n-1) as nat) + if s.at((n-1) as u32).is_some() { 1nat } else { 0nat }
    }
}

// Count through both slab lengths. A grown suffix was empty in the old slab.
proof fn edit<T>(a:&Slab<T>, b:&Slab<T>, i:u32, n:nat)
    requires n <= u32::MAX, forall|j:u32| j != i ==> b.at(j) == a.at(j),
    ensures occupied(b,n) + (if i < n && a.at(i).is_some() {1int} else {0int})
        == occupied(a,n) + (if i < n && b.at(i).is_some() {1int} else {0int}),
        n >= a.size() ==> occupied(a,n) == occupied(a,a.size()),
    decreases n,
{
    if n > 0 {
        edit(a,b,i,(n-1) as nat);
        let j = (n-1) as u32;
        if j >= a.size() { a.outside(j); }
        if j != i { assert(b.at(j) == a.at(j)); }
    }
}

proof fn positive<T>(s:&Slab<T>, i:u32, n:nat)
    requires i < n <= u32::MAX, s.at(i).is_some(),
    ensures occupied(s,n) > 0,
    decreases n,
{
    if i+1 < n { positive(s,i,(n-1) as nat); }
}

// The temporal relation identifies a removal by its changed slot, not by
// assuming that the count fell.
pub(crate) proof fn removed<T>(a:&Roll<T>, b:&Roll<T>, i:u32)
    requires a.valid(), b.valid(), a.live.size() == b.live.size(),
        a.live.at(i).is_some(), b.live.at(i).is_none(),
        forall|j:u32| j != i ==> b.live.at(j) == a.live.at(j),
    ensures a.size() == b.size()+1,
{
    if i >= a.live.size() { a.live.outside(i); }
    edit(&a.live,&b.live,i,a.live.size());
}

impl<T> Roll<T> {
    pub closed spec fn size(&self) -> int { occupied(&self.live,self.live.size()) as int }
    pub(crate) proof fn same_count(&self, other:&Self)
        requires self.live == other.live,
        ensures self.size() == other.size(),
    {}
    pub proof fn listed(&self, i:u32)
        requires self.valid(), self.live.at(i).is_some(),
        ensures self.size() > 0,
    {
        if i >= self.live.size() { self.live.outside(i); }
        positive(&self.live,i,self.live.size());
    }
    pub open spec fn valid(&self) -> bool {
        self.live.valid() && self.live.size() <= u32::MAX && (!self.ending || self.refusing)
            && (!self.refusing || self.left == self.size())
    }
    pub open spec fn complete(&self) -> bool {
        self.refusing && self.pinned_gone && self.size() == 0
    }
    pub open spec fn same_flags(&self, before: &Self) -> bool {
        self.refusing == before.refusing && self.ending == before.ending
            && self.pinned_gone == before.pinned_gone
    }
    pub open spec fn closed_from(&self, before: &Self) -> bool {
        self.valid() && self.refusing && self.live == before.live
            && self.pinned_gone == before.pinned_gone
    }
}
}

include!("../../ritsu/src/core/closing_steps.rs");

verus! {
// Both orders at the bell lock. In the early order an already complete
// scan cannot register. In the late order every still-registered number
// is transferred by the last toll, including any earlier concurrent waiters.
fn last_change<T:Clone>(r:&mut Roll<T>, slot:u32, waiting:&mut Waiting, waker:Waker,
    first:bool, cancel:bool)
    requires old(r).valid(), old(r).ending, old(r).pinned_gone, old(r).size() == 1,
        old(r).live.at(slot).is_some(), old(waiting).valid(), old(waiting).next < u64::MAX,
    ensures final(r).complete(), final(r).left == 0,
        forall|n:u64| !final(waiting).wakers@.contains_key(n),
{
    let mut id = None;
    if !first {
        let ready = r.is_done();
        assert(!ready);
        let _ = waiting.register(&mut id,waker);
        if cancel {
            let previous = waiting.withdraw(id.unwrap());
            assert(previous == Some(waker));
        }
    }
    let (_, toll) = r.leave(slot);
    assert(toll.0);
    let batch = waiting.detach();
    assert forall|n:u64| old(waiting).wakers@.contains_key(n) implies
        batch@.contains_key(n) && #[trigger] batch@[n] == old(waiting).wakers@[n] by {};
    if first { let ready = r.is_done(); assert(ready); }
    else {
        let key = id.unwrap();
        assert(batch@.contains_key(key) == !cancel);
        if !cancel { assert(batch@[key] == waker); }
    }
}

// A worker observing E1 or any later fetch-max cannot resume or park for work.
fn after_stop(word: u8, may_tell: bool)
    requires word >= Stage::Stopping as u8,
{
    assert(Stage::Open as u8 == 0 && Stage::Refusing as u8 == 1);
    assert(Stage::Stopping as u8 == 2 && Stage::Ending as u8 == 3);
    let stage = decode(word);
    let stop = stage.stops_polling();
    let leave = stage.leave_park(may_tell);
    assert(stop && leave);
}
}

fn main() {}
