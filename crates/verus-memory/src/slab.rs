use super::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
use super::{Arena, Key, Strong};
use std::borrow::Borrow;
include!("count_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
count_steps!(rust_items);
include!("group_steps.rs");
group_steps!(rust_items);

// One admission reference plus one per acquisition group. No user callbacks in the
// critical section. The final decrement owns removal from the arena.
include!("slab_header.rs");
include!("commit.rs");
macro_rules! header {
    ($read:ident, $claim:ident, $release:ident, $item:item) => {
        const READ: Ordering = Ordering::$read;
        const CLAIM: Ordering = Ordering::$claim;
        const DEBIT: Ordering = Ordering::$release;
        $item
    };
}
slab_header!(header);
impl<T> Node<T> {
    fn update(&self, f: fn(usize) -> Option<usize>, order: Ordering) -> usize {
        let mut n = self.count.load(READ);
        loop {
            let attempt = group_update!(
                n,
                f,
                next,
                self.count.compare_exchange(n, next, order, READ)
            );
            if let Some(previous) = refresh_word!(n, attempt.expect("invalid reference count")) {
                return previous;
            }
        }
    }
    fn retain(&self) {
        self.update(increment, CLAIM);
    }
    fn release(&self, key: Key) -> Option<Key> {
        release_right(self.update(decrement, DEBIT), key)
    }
}
struct Entry<T> {
    node: Strong<Node<T>>,
    retired: bool,
}
type Shared<T> = Strong<Mutex<Arena<Entry<T>>>>;

/// Shared storage. Retirement forbids new lookups. The last lease
/// releases the retired index. Existing leases can still clone safely.
pub struct ConcurrentSlab<T>(Shared<T>);
impl<T> Default for ConcurrentSlab<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> ConcurrentSlab<T> {
    /// Create an empty slab.
    pub fn new() -> Self {
        Self(Strong::new(Mutex::new(Arena::new())))
    }
    /// Store a value and return its key.
    pub fn insert(&self, value: T) -> Key {
        let node = Strong::new(Node {
            count: AtomicUsize::new(1),
            value,
        });
        self.0.lock().unwrap().insert(Entry {
            node,
            retired: false,
        })
    }
    /// Each independent acquisition owns one logical credit. All its
    /// clones share the credit until the last member of the group drops.
    pub fn acquire(&self, key: Key) -> Option<Lease<T>> {
        self.claim(key, Strong::clone)
            .map(|group| Lease(Strong::new(group)))
    }
    /// Hold a scoped credit without a separate group allocation. The
    /// callback may retire or reacquire the same entry without deadlock.
    pub fn with<R>(&self, key: Key, f: impl FnOnce(&T) -> R) -> Option<R> {
        // This borrow covers the guard's release even if the callback
        // unwinds. Only escaping leases need an owned arena credit.
        let claim = self.claim(key, |arena| arena)?;
        Some(f(&claim.node.value))
    }
    fn claim<'a, A: Borrow<Shared<T>>>(
        &'a self,
        key: Key,
        hold: impl FnOnce(&'a Shared<T>) -> A,
    ) -> Option<Claim<T, A>> {
        let arena = self.0.lock().unwrap();
        let entry = arena.get(key)?;
        if entry.retired {
            return None;
        }
        // Acquire physical handles first. No fallible clone remains
        // after recording the logical group.
        let arena = hold(&self.0);
        let node = entry.node.clone();
        node.retain();
        Some(Claim { key, node, arena })
    }
    /// Reject new lookups of this key. The value is dropped once its last lease
    /// ends. Returns false for an unknown or already retired key.
    pub fn retire(&self, key: Key) -> bool {
        let mut arena = self.0.lock().unwrap();
        let Some(entry) = arena.get_mut(key) else {
            return false;
        };
        if !retire_once(&mut entry.retired) {
            return false;
        }
        if let Some(key) = entry.node.release(key) {
            let removed = arena.remove(key);
            drop(arena);
            drop(removed);
        }
        true
    }
    /// Includes retired entries with outstanding leases.
    pub fn occupied(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

/// Immutable access to one specific allocation. Holds the slab alive.
pub struct Lease<T>(Strong<Claim<T>>);

struct Claim<T, A: Borrow<Shared<T>> = Shared<T>> {
    key: Key,
    arena: A,
    node: Strong<Node<T>>,
}
impl<T> Clone for Lease<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> std::ops::Deref for Lease<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0.node.value
    }
}
impl<T, A: Borrow<Shared<T>>> Drop for Claim<T, A> {
    fn drop(&mut self) {
        if let Some(key) = self.node.release(self.key) {
            let removed = self.arena.borrow().lock().unwrap().remove(key);
            debug_assert!(removed.is_some());
            drop(removed);
        }
    }
}
