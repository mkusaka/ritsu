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

struct Cell<T> {
    generation: u64,
    value: Option<T>,
    next: Option<usize>,
}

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
        let index = match self.free {
            Some(index) => {
                self.free = self.slots[index].next.take();
                index
            }
            None => {
                self.slots.push(Cell {
                    generation: 0,
                    value: None,
                    next: None,
                });
                self.slots.len() - 1
            }
        };
        let cell = &mut self.slots[index];
        place(&mut cell.value, value);
        self.len += 1;
        Key {
            arena: self.id,
            index,
            generation: cell.generation,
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
        let cell = &mut self.slots[key.index];
        let old = remove(&mut cell.value);
        if let Some(next) = advance(cell.generation) {
            cell.generation = next;
            cell.next = self.free.replace(key.index);
        }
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
