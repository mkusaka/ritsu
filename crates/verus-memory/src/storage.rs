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
    pub fn new() -> Self {
        let mut id = NEXT_ARENA.load(Ordering::Relaxed);
        loop {
            let next = id.checked_add(1).expect("arena identifiers exhausted");
            match NEXT_ARENA.compare_exchange(id, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(actual) => id = actual,
            }
        }
        Self {
            id,
            slots: Vec::new(),
            free: None,
            len: 0,
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// Iterate over occupied cells in slot order. Scans all allocated slots.
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().filter_map(|slot| slot.value.as_ref())
    }
    pub fn insert(&mut self, value: T) -> Key {
        let (index, generation) = allocate_cell(&mut self.slots, &mut self.free, value);
        self.len += 1;
        Key {
            arena: self.id,
            index,
            generation,
        }
    }
    pub fn get(&self, key: Key) -> Option<&T> {
        if key.arena != self.id {
            return None;
        }
        let cell = self.slots.get(key.index)?;
        if !matches_generation(key.generation, cell.generation) {
            return None;
        }
        cell.value.as_ref()
    }
    pub fn get_mut(&mut self, key: Key) -> Option<&mut T> {
        if key.arena != self.id {
            return None;
        }
        let cell = self.slots.get_mut(key.index)?;
        if !matches_generation(key.generation, cell.generation) {
            return None;
        }
        cell.value.as_mut()
    }
    pub fn remove(&mut self, key: Key) -> Option<T> {
        self.get(key)?;
        let old = retire_cell(&mut self.slots[key.index], key.index, &mut self.free);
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
