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
}
