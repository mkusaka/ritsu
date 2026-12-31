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
struct Waker { id: u64 }
struct Waiting {
    next: u64,
    wakers: BTreeMap<u64, Waker>,
}
impl Waiting {
    spec fn valid(&self) -> bool {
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

spec fn occupied<T>(s: &Slab<T>, n:nat) -> nat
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

impl<T> Roll<T> {
    pub closed spec fn size(&self) -> int { occupied(&self.live,self.live.size()) as int }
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

include!("../src/closing_steps.rs");

verus! {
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
