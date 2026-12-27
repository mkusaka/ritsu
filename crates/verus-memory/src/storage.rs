include!("storage_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
storage_steps!(rust_items);

use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT_ARENA: AtomicUsize = AtomicUsize::new(0);

/// Unique within this process. Keys from another arena are rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    arena: usize,
    index: usize,
    generation: u64,
}

include!("arena_steps.rs");
arena_steps!(rust_items);
include!("arena_lookup.rs");
arena_lookup!(rust_items);
include!("arena_claim.rs");
arena_claim!(rust_items);

/// Owner-local storage. Exhausted generations permanently retire their index.
pub struct Arena<T> {
    id: usize,
    slots: Vec<Cell<T>>,
    free: Option<usize>,
    len: usize,
}
impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> Arena<T> {
    /// Create an empty arena with its own identity.
    ///
    /// # Panics
    /// Panics if the process has exhausted arena identities.
    pub fn new() -> Self {
        let id = claim_identifier(&NEXT_ARENA).expect("arena identifiers exhausted");
        Self {
            id,
            slots: Vec::new(),
            free: None,
            len: 0,
        }
    }
    /// Number of stored values.
    pub fn len(&self) -> usize {
        self.len
    }
    /// Whether the arena stores nothing.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// Iterate over occupied cells in slot order. Scans all allocated slots.
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().filter_map(|slot| slot.value.as_ref())
    }
    /// Store a value and return its key.
    pub fn insert(&mut self, value: T) -> Key {
        let (index, generation) = allocate_cell(&mut self.slots, &mut self.free, value);
        self.len += 1;
        Key {
            arena: self.id,
            index,
            generation,
        }
    }
    fn index(&self, key: Key) -> Option<usize> {
        locate(&self.slots, self.id, key.arena, key.index, key.generation)
    }
    /// Look up a value. None for a removed value or a key of another arena.
    pub fn get(&self, key: Key) -> Option<&T> {
        self.slots[self.index(key)?].value.as_ref()
    }
    /// Look up a value for modification, like [`Arena::get`].
    pub fn get_mut(&mut self, key: Key) -> Option<&mut T> {
        let index = self.index(key)?;
        self.slots[index].value.as_mut()
    }
    /// Remove a value. Its key never becomes valid again.
    pub fn remove(&mut self, key: Key) -> Option<T> {
        let index = self.index(key)?;
        let old = retire_cell(&mut self.slots[index], index, &mut self.free);
        self.len -= 1;
        old
    }
}

#[cfg(test)]
#[test]
fn exhausted_cells_are_never_reissued() {
    let mut arena = Arena::new();
    let mut key = arena.insert(1);
    arena.slots[0].generation = u64::MAX;
    key.generation = u64::MAX;
    assert_eq!(arena.remove(key), Some(1));
    assert_ne!(arena.insert(2).index, key.index);
}

#[cfg(test)]
#[test]
fn last_generation_is_reused_once_then_skipped() {
    let mut arena = Arena::new();
    let first = arena.insert(10);
    let mut last = arena.insert(20);
    let keep = arena.insert(30);
    last.generation = u64::MAX - 1;
    arena.slots[last.index].generation = last.generation;
    assert_eq!(arena.remove(first), Some(10));
    assert_eq!(arena.remove(last), Some(20));
    let max = arena.insert(40);
    assert_eq!(max.index, last.index);
    assert_eq!(max.generation, u64::MAX);
    assert_eq!(arena.remove(last), None);
    assert_eq!(arena.remove(max), Some(40));
    let next = arena.insert(50);
    assert_eq!(next.index, first.index);
    let fresh = arena.insert(60);
    assert_ne!(fresh.index, max.index);
    assert_eq!(arena.get(max), None);
    assert_eq!(arena.get(first), None);
    assert_eq!(arena.get(keep), Some(&30));
    assert!(arena.values().copied().eq([50, 30, 60]));
    assert_eq!(arena.len(), 3);
}
