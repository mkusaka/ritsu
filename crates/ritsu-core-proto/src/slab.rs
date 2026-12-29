//! Values with small numbers as names. A free number is used again.
pub(crate) struct Slab<T> {
    entries: Vec<Entry<T>>,
    free: Option<u32>,
}

enum Entry<T> {
    Full(T),
    Free(Option<u32>),
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            free: None,
        }
    }
}

impl<T> Slab<T> {
    pub(crate) fn has_room(&self, limit: u32) -> bool {
        self.free.is_some() || self.places() < limit
    }

    pub(crate) fn insert(&mut self, value: T) -> u32 {
        let Some(slot) = self.free else {
            self.entries.push(Entry::Full(value));
            return u32::try_from(self.entries.len() - 1).expect("too many entries");
        };
        let entry = &mut self.entries[slot as usize];
        if let Entry::Free(next) = std::mem::replace(entry, Entry::Full(value)) {
            self.free = next;
        }
        slot
    }

    pub(crate) fn get(&self, slot: u32) -> Option<&T> {
        match self.entries.get(slot as usize) {
            Some(Entry::Full(value)) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn get_mut(&mut self, slot: u32) -> Option<&mut T> {
        match self.entries.get_mut(slot as usize) {
            Some(Entry::Full(value)) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn remove(&mut self, slot: u32) -> Option<T> {
        let entry = self.entries.get_mut(slot as usize)?;
        if matches!(entry, Entry::Free(_)) {
            return None;
        }
        match std::mem::replace(entry, Entry::Free(self.free)) {
            Entry::Full(value) => {
                self.free = Some(slot);
                Some(value)
            }
            Entry::Free(_) => None,
        }
    }

    /// All places, also free ones. The next new one gets this number.
    pub(crate) fn places(&self) -> u32 {
        self.entries.len() as u32
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().filter_map(|entry| match entry {
            Entry::Full(value) => Some(value),
            Entry::Free(_) => None,
        })
    }
}
