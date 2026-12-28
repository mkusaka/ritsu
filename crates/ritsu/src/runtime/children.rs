//! What `JoinSet` does with the handles of its children. It works with any kind of handle,
//! so the task core in `ritsu-core-proto` uses it too.
//!
//! `proofs/children.rs` proves for any handle that no child is lost and no key comes twice. It
//! reads this file as it is compiled. `Member` in the proof says what a handle has to do for that.
use super::ready::Ready;
pub use super::ready::{Completion, Member};
use std::{sync::Arc, task::Poll};
use verus_memory::{Arena, Key};

#[cfg(verus_only)]
use super::*;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Children that are joined as they finish. A key never names a later child.
#[cfg_attr(verus_only, verus_verify)]
pub struct ReadySet<H> {
    tasks: Arena<H>,
    ready: Arc<Ready>,
}

#[cfg(verus_only)]
verus! {
impl<H> ReadySet<H> {
    pub closed spec fn children(&self) -> Map<Key, H> { self.tasks@ }
    pub closed spec fn is_sound(&self) -> bool { self.ready.id() == self.tasks.id() }
}
}

impl<H> Default for ReadySet<H> {
    fn default() -> Self {
        Self {
            tasks: Arena::new(),
            ready: Arc::default(),
        }
    }
}
impl<H> ReadySet<H> {
    /// Children whose output was not returned.
    pub fn len(&self) -> usize {
        self.tasks.len()
    }
    /// Whether every output was returned.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }
    /// The handle of a child that was not joined.
    pub fn get(&self, key: Key) -> Option<&H> {
        self.tasks.get(key)
    }
    /// As [`Self::get`].
    pub fn get_mut(&mut self, key: Key) -> Option<&mut H> {
        self.tasks.get_mut(key)
    }
    /// The handles of all children that were not joined.
    pub fn values(&self) -> impl Iterator<Item = &H> {
        self.tasks.values()
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<H> ReadySet<H> {
    /// Add a child.
    #[cfg_attr(verus_only, verus_spec(key =>
        requires old(self).is_sound(),
        ensures final(self).is_sound(), final(self).children() == old(self).children().insert(key, task), !old(self).children().contains_key(key),
    ))]
    pub fn insert(&mut self, task: H) -> Key {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut hand = Hand::empty(); }
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut hand) }
        let key = self.tasks.insert(task);
        #[cfg(verus_only)]
        proof_with! { Tracked(&mut hand) }
        self.ready.push(key);
        #[cfg(verus_only)]
        proof! { assert(hand.is_empty()); }
        key
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<H: Member> ReadySet<H> {
    /// Wait for any child to finish. None if the set is empty. Dropping the wait loses no
    /// child and no output.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).is_sound(),
        ensures final(self).is_sound(), joined(old(self).children().dom(), final(self).children().dom(), out),
    ))]
    pub async fn join_next(&mut self) -> Option<(Key, H::Output)> {
        #[cfg(verus_only)]
        proof_decl! { let tracked mut hand = Hand::empty(); }
        #[cfg_attr(verus_only, verus_spec(invariant
            hand.is_empty(), self.is_sound(), self.children().dom() =~= old(self).children().dom()))]
        while !self.tasks.is_empty() {
            crate::coop::checkpoint().await;
            // Pop a ready key without cloning the parent waker. On a
            // miss, Next rechecks under the registration lock.
            #[cfg(verus_only)]
            proof_with! { Tracked(&mut hand) }
            let available = self.ready.take();
            let key = match available {
                Some(key) => key,
                None => {
                    #[cfg(verus_only)]
                    proof_with! { Tracked(&mut hand) }
                    let next = self.ready.next();
                    next.await
                }
            };
            #[cfg(verus_only)]
            proof! { hand.arrived(key); self.tasks.is_live(&hand); }
            // No suspension between removing a key and either taking its
            // result or installing the sole callback for its next appearance.
            let task = self.tasks.get_mut(key).expect("live join key");
            #[cfg(verus_only)]
            proof_decl! { let ghost lent = hand.lend(task); }
            let result = task.poll_member(Ready::completion(&self.ready, key));
            #[cfg(verus_only)]
            proof! { if result is Pending { hand.left(task, lent); } else { hand.take_back(task); } }
            if let Poll::Ready(result) = result {
                #[cfg(verus_only)]
                proof_with! { Tracked(&mut hand) }
                self.tasks.remove(key);
                #[cfg(verus_only)]
                proof! { assert(hand.is_empty()); }
                return Some((key, result));
            }
        }
        None
    }
}
