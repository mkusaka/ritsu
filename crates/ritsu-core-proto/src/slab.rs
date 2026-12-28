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

    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.behind(None).map(|(_, value)| value)
    }

    /// The values behind this place, in order.
    pub(crate) fn behind(&self, last: Option<u32>) -> impl Iterator<Item = (u32, &T)> {
        let first = last.map_or(0, |last| last + 1);
        let entries = (first..).zip(self.entries.iter().skip(first as usize));
        entries.filter_map(|(place, entry)| match entry {
            Entry::Full(value) => Some((place, value)),
            Entry::Free(_) => None,
        })
    }
}
