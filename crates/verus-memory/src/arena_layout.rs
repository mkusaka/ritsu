/// Unique within this process. Keys from another arena are rejected.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    arena: usize,
    index: usize,
    generation: u64,
}

/// Owner-local storage. Exhausted generations permanently retire their index.
#[cfg_attr(verus_only, verus_verify)]
pub struct Arena<T> {
    id: usize,
    slots: Vec<Cell<T>>,
    free: Option<usize>,
    len: usize,
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires id < usize::MAX,
    ensures out.id == id, out.slots.len() == 0, out.free.is_none(), out.len == 0,
))]
fn empty_arena<T>(id: usize) -> Arena<T> {
    Arena {
        id,
        slots: Vec::new(),
        free: None,
        len: 0,
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_some() == slot.value.is_some(),
        out.is_some() ==> Some(*out.unwrap()) == slot.value,
))]
fn borrow_value<T>(slot: &Cell<T>) -> Option<&T> {
    slot.value.as_ref()
}

impl<T> Arena<T> {
    /// Number of stored values.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.occupied_count()))]
    pub fn len(&self) -> usize {
        self.len
    }
    /// Whether the arena stores nothing.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == (self.occupied_count() == 0)))]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        ensures out == if valid_key(self, key) { Some(key.index) } else { None },
    ))]
    fn index(&self, key: Key) -> Option<usize> {
        locate(
            self.slots.as_slice(),
            self.id,
            key.arena,
            key.index,
            key.generation,
        )
    }

    /// Store a value and return its key.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires insert_ready(old(self)),
        ensures inserted(old(self), final(self), value, out),
    ))]
    pub fn insert(&mut self, value: T) -> Key {
        let (index, generation) = allocate_cell(&mut self.slots, &mut self.free, value);
        self.len += 1;
        Key {
            arena: self.id,
            index,
            generation,
        }
    }

    /// Look up a value. None for a removed value or a key of another arena.
    #[cfg_attr(verus_only, verus_spec(out =>
        ensures out.is_some() == valid_key(self, key),
            out.is_some() ==> Some(*out.unwrap()) == resident(self, key),
    ))]
    pub fn get(&self, key: Key) -> Option<&T> {
        match self.index(key) {
            Some(index) => self.slots[index].value.as_ref(),
            None => None,
        }
    }

    /// Look up a value for modification, like [`Arena::get`].
    #[cfg_attr(verus_only, verus_spec(out =>
        ensures out.is_some() == valid_key(old(self), key),
            if out.is_some() {
                &&& Some(*out.unwrap()) == resident(old(self), key)
                &&& edited(old(self), final(self), key, *final(out.unwrap()))
            } else { *final(self) == *old(self) },
    ))]
    pub fn get_mut(&mut self, key: Key) -> Option<&mut T> {
        match self.index(key) {
            Some(index) => self.slots[index].value.as_mut(),
            None => None,
        }
    }

    /// Remove a value. Its key never becomes valid again.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires removal_ready(old(self), key),
        ensures removed_key(old(self), final(self), key, out),
    ))]
    pub fn remove(&mut self, key: Key) -> Option<T> {
        match self.index(key) {
            Some(index) => {
                let old = retire_cell(&mut self.slots[index], index, &mut self.free);
                self.len -= 1;
                old
            }
            None => None,
        }
    }
}
