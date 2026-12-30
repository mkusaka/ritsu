// One queue lock at a time. See docs/task-core-shutdown.md for the refinement gaps.
#![feature(proc_macro_hygiene)]
#![allow(dead_code)]
use std::collections::BTreeMap;
use vstd::prelude::*;
use vstd::std_specs::btree::*;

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
trait Rolls {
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
    pub live: Members<T>,
    pub left: usize,
    pub refusing: bool,
    pub ending: bool,
    pub pinned_gone: bool,
}

pub open spec fn occupied<T>(s: Seq<Option<T>>) -> int
    decreases s.len(),
{
    if s.len() == 0 { 0 } else {
        occupied(s.drop_last()) + if s.last().is_some() { 1int } else { 0int }
    }
}

proof fn nonnegative<T>(s: Seq<Option<T>>)
    ensures occupied(s) >= 0,
    decreases s.len(),
{
    if s.len() > 0 { nonnegative(s.drop_last()); }
}

// Arbitrary holes for recount. Updates model cardinality, not physical
// slot selection. Only the postconditions of these adapters reach the roll.
pub struct Members<T>(pub Vec<Option<T>>);
impl<T> Members<T> {
    fn places(&self) -> (n: u32)
        requires self.0@.len() <= u32::MAX,
        ensures n == self.0@.len(),
    { self.0.len() as u32 }

    fn get(&self, i: u32) -> (out: Option<&T>)
        requires i < self.0@.len(),
        ensures out.is_some() == self.0@[i as int].is_some(),
    { self.0[i as usize].as_ref() }

    fn insert(&mut self, member: T) -> (slot: u32)
        requires old(self).0@.len() < u32::MAX,
        ensures final(self).0@.len() <= u32::MAX, final(self).0@.contains(Some(member)),
            occupied(final(self).0@) == occupied(old(self).0@) + 1,
    {
        let slot = self.0.len() as u32;
        self.0.push(Some(member));
        assert(self.0@.drop_last() =~= old(self).0@);
        assert(self.0@[slot as int] == Some(member));
        slot
    }

    fn remove(&mut self, place: u32) -> (out: Option<T>)
        ensures final(self).0@.len() <= old(self).0@.len(),
            occupied(final(self).0@) + (if out.is_some() { 1int } else { 0int }) == occupied(old(self).0@),
            out.is_some() ==> occupied(old(self).0@) > 0,
    {
        if (place as usize) < self.0.len() {
            let out = self.0.pop().unwrap();
            assert(self.0@ =~= old(self).0@.drop_last());
            proof { nonnegative(self.0@); }
            out
        } else { None }
    }
}

impl<T> Roll<T> {
    pub open spec fn size(&self) -> int { occupied(self.live.0@) }
    pub open spec fn valid(&self) -> bool {
        self.live.0@.len() <= u32::MAX && (!self.ending || self.refusing)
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
