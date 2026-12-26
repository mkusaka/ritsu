use super::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use super::{Arena, Key};
include!("count_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
count_steps!(rust_items);

// One admission reference plus one per lease. No user callbacks in the
// critical section. The final decrement owns removal from the arena.
struct Node<T> {
    count: AtomicUsize,
    value: T,
}
impl<T> Node<T> {
    fn update(&self, f: fn(usize) -> Option<usize>, order: Ordering) -> usize {
        let mut n = self.count.load(Ordering::Relaxed);
        loop {
            let next = f(n).expect("invalid reference count");
            match self
                .count
                .compare_exchange(n, next, order, Ordering::Relaxed)
            {
                Ok(previous) => return previous,
                Err(actual) => n = actual,
            }
        }
    }
    fn retain(&self) {
        self.update(increment, Ordering::Relaxed);
    }
    fn release(&self) -> bool {
        self.update(decrement, Ordering::AcqRel) == 1
    }
}
struct Entry<T> {
    node: Arc<Node<T>>,
    retired: bool,
}
type Shared<T> = Arc<Mutex<Arena<Entry<T>>>>;

/// Shared storage. Retirement forbids new lookups. The last lease
/// releases the retired index. Existing leases can still clone safely.
pub struct ConcurrentSlab<T>(Shared<T>);
impl<T> Default for ConcurrentSlab<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> ConcurrentSlab<T> {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Arena::new())))
    }
    pub fn insert(&self, value: T) -> Key {
        let node = Arc::new(Node {
            count: AtomicUsize::new(1),
            value,
        });
        self.0.lock().unwrap().insert(Entry {
            node,
            retired: false,
        })
    }
    pub fn acquire(&self, key: Key) -> Option<Lease<T>> {
        let arena = self.0.lock().unwrap();
        let entry = arena.get(key)?;
        if entry.retired {
            return None;
        }
        entry.node.retain();
        Some(Lease {
            key,
            node: entry.node.clone(),
            arena: self.0.clone(),
        })
    }
    pub fn retire(&self, key: Key) -> bool {
        let mut arena = self.0.lock().unwrap();
        let Some(entry) = arena.get_mut(key) else {
            return false;
        };
        if entry.retired {
            return false;
        }
        entry.retired = true;
        if entry.node.release() {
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
pub struct Lease<T> {
    key: Key,
    arena: Shared<T>,
    node: Arc<Node<T>>,
}
impl<T> Clone for Lease<T> {
    fn clone(&self) -> Self {
        self.node.retain();
        Self {
            key: self.key,
            arena: self.arena.clone(),
            node: self.node.clone(),
        }
    }
}
impl<T> std::ops::Deref for Lease<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.node.value
    }
}
impl<T> Drop for Lease<T> {
    fn drop(&mut self) {
        if self.node.release() {
            let removed = self.arena.lock().unwrap().remove(self.key);
            debug_assert!(removed.is_some());
            drop(removed);
        }
    }
}
