// The set behind JoinSet, for any kind of handle. Verus reads src/runtime/children.rs as it is
// compiled.
//
// Proved for any handle that keeps the contract of `Member` below:
//
// - `join_next` finds a child for each key that it gets, so it never panics for that.
// - It returns a child of the set with its own key and takes that child out, or None if the set
//   is empty. All others stay.
// - No child is lost. After `insert` its key is in the queue. A key that was taken from the
//   queue ends in one of two ways: the child leaves the set with its output, or its handle owes
//   a signal for this key. `Hand` accounts for that, because Verus lets a right be forgotten.
// - There is one right to signal for each child, so its key is at most once in the queue.
//
// Replaced here:
// - src/runtime/ready.rs. That its queue returns each key once that was pushed, with the right
//   that came with it, is assumed. crates/verus-memory/check-arena.py checks the text of its
//   functions and proves the steps of its queue and of its waiter.
// - `Arena`, with the contract that crates/verus-memory proves for it.
//
// Assumed: a handle that owes a signal gives it when the output is there, so a task that never
// ends never signals. That each handle keeps the contract is not proved here. For the one of
// `ritsu` check-arena.py proves the steps of its poll_member. The one of ritsu-core-proto is
// tested by tests/group_check.rs there.
//
// Not covered: the wait can be dropped at an await. Both lie outside the time in which a key is
// in the hand, except in `Next`, which takes a key only when it returns it.
#![feature(proc_macro_hygiene)]
#![allow(unused)]
use vstd::prelude::*;
use vstd::resource::map::*;
use vstd::resource::Loc;
use verus_memory::Key;
verus! {
pub type Right = GhostPointsTo<Key, ()>;
// What the owner of a set has to account for: the key that it took last, and the right to
// signal it. The right goes to the handle for a poll.
pub tracked struct Hand { pub right: Option<Right>, pub ghost key: Option<Key>, pub ghost waits: bool }
impl Hand {
    pub open spec fn is_empty(self) -> bool { self.key is None && self.right is None && !self.waits }
    pub open spec fn has(self, id: Loc, key: Key) -> bool {
        !self.waits && self.key == Some(key) && self.right is Some && self.right->0.id() == id && self.right->0.key() == key
    }
    pub proof fn empty() -> (tracked out: Hand) ensures out.is_empty() { Hand { right: None, key: None, waits: false } }
    // The handle gets the right for a poll.
    pub proof fn lend<H: ready::Member>(tracked &mut self, tracked task: &mut H) -> (out: Right)
        requires old(self).right is Some, !old(self).waits,
        ensures final(self).right is None, final(self).key == old(self).key, !final(self).waits, Some(out) == old(self).right, final(task).right() == old(self).right
    { let ghost out = self.right->0; task.grant(self.right.tracked_take()); out }
    // The output came. The right was not used.
    pub proof fn take_back<H: ready::Member>(tracked &mut self, tracked task: &mut H)
        requires old(task).right() is Some,
        ensures final(self).right == old(task).right(), final(self).key == old(self).key, final(self).waits == old(self).waits
    { self.right = Some(task.give_back()); }
    // The handle has to signal. So this key is accounted for.
    pub proof fn left<H: ready::Member>(tracked &mut self, tracked task: &H, right: Right)
        requires old(self).right is None, !old(self).waits, old(self).key == Some(right.key()), task.owes(right),
        ensures final(self).is_empty()
    { self.key = None; }
    // The awaited key is there.
    pub proof fn arrived(tracked &mut self, key: Key)
        requires old(self).key == Some(key), old(self).right is Some,
        ensures final(self).right == old(self).right, final(self).key == old(self).key, !final(self).waits
    { self.waits = false; }
}
pub open spec fn joined<T>(before: Set<Key>, after: Set<Key>, out: Option<(Key, T)>) -> bool {
    match out {
        None => before =~= Set::empty() && after =~= Set::empty(),
        Some((key, _)) => before.contains(key) && after =~= before.remove(key),
    }
}
}
pub mod coop { use super::*; verus! { pub async fn checkpoint() {} } }
pub mod verus_memory { use super::*; verus! {
#[derive(Clone, Copy)]
pub struct Key { pub arena: usize, pub index: usize, pub generation: u64 }
pub struct Arena<T> { items: Ghost<Map<Key, T>>, rights: Tracked<GhostMapAuth<Key, ()>> }
impl<T> Arena<T> {
    pub closed spec fn view(&self) -> Map<Key, T> { self.items@ }
    pub closed spec fn id(&self) -> Loc { self.rights@.id() }
    #[verifier::type_invariant]
    spec fn same(&self) -> bool { self.items@.dom() == self.rights@@.dom() }
    pub proof fn is_live(tracked &self, tracked hand: &Hand)
        requires hand.right is Some, hand.right->0.id() == self.id(),
        ensures self@.contains_key(hand.right->0.key()),
    { use_type_invariant(self); hand.right.tracked_borrow().agree(self.rights.borrow()); }
    #[verifier::external_body]
    pub fn is_empty(&self) -> (out: bool) ensures out == (self@.dom() =~= Set::<Key>::empty()) { unimplemented!() }
    #[verifier::external_body]
    pub fn get_mut(&mut self, key: Key) -> (out: Option<&mut T>)
        ensures
            final(self).id() == old(self).id(), out is Some == old(self)@.contains_key(key),
            match out { Some(item) => *item == old(self)@[key] && final(self)@ == old(self)@.insert(key, *final(item)), None => final(self)@ == old(self)@ },
    { unimplemented!() }
}
}
// Only for the parts of the file that need no proof.
impl<T> Arena<T> {
    pub fn new() -> Self { unimplemented!() }
    pub fn len(&self) -> usize { unimplemented!() }
    pub fn get(&self, _: Key) -> Option<&T> { unimplemented!() }
    pub fn values(&self) -> std::iter::Empty<&T> { unimplemented!() }
}
#[verus_verify]
impl<T> Arena<T> {
    #[verus_spec(key => with Tracked(hand): Tracked<&mut Hand>
        requires old(hand).is_empty(),
        ensures !old(self)@.contains_key(key), final(self)@ == old(self)@.insert(key, value), final(self).id() == old(self).id(), final(hand).has(final(self).id(), key))]
    #[verifier::external_body]
    pub fn insert(&mut self, value: T) -> Key { unimplemented!() }
    #[verus_spec(out => with Tracked(hand): Tracked<&mut Hand>
        requires old(hand).has(old(self).id(), key),
        ensures final(self)@ == old(self)@.remove(key), final(self).id() == old(self).id(), final(hand).is_empty())]
    #[verifier::external_body]
    pub fn remove(&mut self, key: Key) -> Option<T> { unimplemented!() }
}
}
pub mod ready { use super::*; use super::verus_memory::*; use std::sync::Arc; use std::task::Poll; use vstd::future::*; use std::future::Future;
verus! {
// The queue of keys that may be polled. With each key it has the right to it.
pub struct Ready { owner: Ghost<Loc> }
impl Ready {
    pub closed spec fn id(&self) -> Loc { self.owner@ }
    pub fn completion<'a>(this: &'a Arc<Ready>, key: Key) -> (out: impl FnOnce() -> Completion + use<'a>)
        ensures out.requires(()), forall|made: Completion| #[trigger] out.ensures((), made) ==> made.is_for(this.id(), key),
    { move || -> (made: Completion) ensures made.is_for(this.id(), key) { Completion::new(key, this.clone()) } }
}
pub struct Completion { pub key: Key, pub ready: Arc<Ready> }
impl Completion {
    pub open spec fn is_for(&self, id: Loc, key: Key) -> bool { self.key == key && self.ready.id() == id }
    pub fn new(key: Key, ready: Arc<Ready>) -> (out: Self) ensures out.key == key, out.ready == ready { Completion { key, ready } }
}
// The borrow keeps the hand unavailable while the result is still pending.
pub struct Next<'a> { hand: Tracked<&'a mut Hand> }
impl Next<'_> { #[verifier::prophetic] pub uninterp spec fn key(self) -> Key; }
impl FutureSpecImpl for Next<'_> {
    open spec fn obeys_future_laws(&self) -> bool { true }
    #[verifier::prophetic]
    open spec fn view(&self) -> Key { self.key() }
}
impl Future for Next<'_> { type Output = Key; #[verifier::external_body] fn poll(self: core::pin::Pin<&mut Self>, _: &mut core::task::Context<'_>) -> core::task::Poll<Key> { unimplemented!() } }

// What a set needs from the handle of a child.
pub trait Member: Sized {
    type Output;
    // The right to one signal, while it lies in the handle and nobody can use it.
    spec fn right(&self) -> Option<Right>;
    // It keeps a Completion for this right and signals it once, as soon as the output is there.
    spec fn owes(&self, right: Right) -> bool;
    proof fn grant(tracked &mut self, tracked right: Right)
        ensures final(self).right() == Some(right);
    proof fn give_back(tracked &mut self) -> (tracked right: Right)
        requires old(self).right() is Some,
        ensures Some(right) == old(self).right();
    fn poll_member<F: FnOnce() -> Completion>(&mut self, make: F) -> (out: Poll<Self::Output>)
        requires
            old(self).right() is Some, make.requires(()),
            forall|made: Completion| #[trigger] make.ensures((), made) ==> made.is_for(old(self).right()->0.id(), old(self).right()->0.key()),
        ensures
            out is Pending ==> final(self).right() is None && final(self).owes(old(self).right()->0),
            out is Ready ==> final(self).right() == old(self).right();
}
}
impl Default for Ready { fn default() -> Self { unimplemented!() } }
#[verus_verify]
impl Ready {
    #[verus_spec(with Tracked(hand): Tracked<&mut Hand> requires old(hand).has(self.id(), key) ensures final(hand).is_empty())]
    #[verifier::external_body]
    pub fn push(&self, key: Key) { unimplemented!() }
    #[verus_spec(out => with Tracked(hand): Tracked<&mut Hand> requires old(hand).is_empty() ensures match out { Some(key) => final(hand).has(self.id(), key), None => final(hand).is_empty() })]
    #[verifier::external_body]
    pub fn take(&self) -> Option<Key> { unimplemented!() }
    // Construction cannot give out a right: the queue can still be empty until poll returns Ready.
    #[verus_spec(out => with Tracked(hand): Tracked<&'a mut Hand> requires old(hand).is_empty()
        ensures out.awaited() ==> final(hand).waits && final(hand).key == Some(out.key()) &&
            final(hand).right is Some && final(hand).right->0.id() == self.id() && final(hand).right->0.key() == out.key(),
            !out.awaited() ==> final(hand).is_empty())]
    #[verifier::external_body]
    pub fn next<'a>(&'a self) -> Next<'a> { unimplemented!() }
}
}
#[path = "../src/runtime/children.rs"]
mod children;
fn main() {}
