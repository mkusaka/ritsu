//! Values with small numbers as names. A free number is used again.
#[cfg(verus_only)]
use super::*;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Slab<T> {
    entries: Vec<Entry<T>>,
    free: Option<u32>,
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Entry<T> {
    Full(T),
    Free(Option<u32>),
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Self::empty()
    }
}

#[cfg(verus_only)]
verus! {
impl<T> Slab<T> {
    pub closed spec fn valid(&self) -> bool {
        self.entries@.len() <= u32::MAX && (exists|p: Seq<u32>| linked(self.entries@, self.free, p))
    }
    pub closed spec fn at(&self, i: u32) -> Option<T> {
        if i < self.entries@.len() {
            match self.entries@[i as int] { Entry::Full(v) => Some(v), _ => None }
        } else { None }
    }
    pub closed spec fn size(&self) -> nat { self.entries@.len() }
    pub(crate) proof fn outside(&self, i: u32)
        requires i >= self.size(),
        ensures self.at(i).is_none(),
    {}
    pub(crate) closed spec fn head(&self) -> Option<u32> { self.free }
    pub closed spec fn capacity_left(&self) -> bool {
        self.free.is_some() || self.entries@.len() < u32::MAX
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl<T> Slab<T> {
    #[cfg_attr(verus_only, verus_spec(s => ensures s.valid(), s.capacity_left(), forall|i: u32| s.at(i).is_none()))]
    pub(super) fn empty() -> Self {
        #[cfg(verus_only)]
        proof! { reveal(linked); assert(linked(Seq::<Entry<T>>::empty(), None, Seq::empty())); }
        Self {
            entries: Vec::new(),
            free: None,
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => requires self.valid(),
        ensures out == (self.head().is_some() || self.size() < limit),
            out ==> self.capacity_left(),
    ))]
    pub(crate) fn has_room(&self, limit: u32) -> bool {
        self.free.is_some() || self.places() < limit
    }

    #[cfg_attr(verus_only, verus_spec(slot =>
        requires old(self).valid(), old(self).capacity_left(),
        ensures final(self).valid(), old(self).at(slot).is_none(), final(self).at(slot) == Some(value),
            old(self).size() <= final(self).size() <= u32::MAX, slot < final(self).size(),
            forall|i: u32| i != slot ==> final(self).at(i) == old(self).at(i),
    ))]
    pub(crate) fn insert(&mut self, value: T) -> u32 {
        let Some(slot) = self.free else {
            self.entries.push(Entry::Full(value));
            #[cfg(verus_only)]
            proof! { grow(old(self).entries@, value); }
            return u32::try_from(self.entries.len() - 1).expect("too many entries");
        };
        #[cfg(verus_only)]
        proof! { reuse(old(self).entries@, slot, value); }
        let entry = &mut self.entries[slot as usize];
        let mut previous = Entry::Full(value);
        std::mem::swap(entry, &mut previous);
        if let Entry::Free(next) = previous {
            self.free = next;
        }
        #[cfg(verus_only)]
        proof! {
            assert(self.entries@ =~= old(self).entries@.update(slot as int, Entry::Full(value)));
            assert(self.free == next(old(self).entries@[slot as int]));
        }
        slot
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures match out {
        Some(v) => self.at(slot) == Some(*v), None => self.at(slot).is_none(),
    }))]
    pub(crate) fn get(&self, slot: u32) -> Option<&T> {
        match self.entries.get(slot as usize) {
            Some(Entry::Full(value)) => Some(value),
            _ => None,
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => requires old(self).valid(),
        ensures final(self).valid(), forall|i: u32| i != slot ==> final(self).at(i) == old(self).at(i),
            match out {
                Some(v) => old(self).at(slot) == Some(*v) && final(self).at(slot) == Some(*final(v)),
                None => old(self).at(slot).is_none() && final(self).at(slot).is_none(),
            },
    ))]
    pub(crate) fn get_mut(&mut self, slot: u32) -> Option<&mut T> {
        match self.entries.get_mut(slot as usize) {
            Some(Entry::Full(value)) => {
                #[cfg(verus_only)]
                proof! { edit_value(old(self).entries@, old(self).free, slot, *final(value)); }
                Some(value)
            }
            _ => {
                #[cfg(verus_only)]
                proof! {
                    let a = old(self).entries@;
                    if slot < a.len() { assert(a.update(slot as int, a[slot as int]) =~= a); }
                }
                None
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => requires old(self).valid(),
        ensures final(self).valid(), out == old(self).at(slot), final(self).at(slot).is_none(),
            final(self).size() == old(self).size(),
            final(self).head() == (if out.is_some() { Some(slot) } else { old(self).head() }),
            forall|i: u32| i != slot ==> final(self).at(i) == old(self).at(i),
    ))]
    pub(crate) fn remove(&mut self, slot: u32) -> Option<T> {
        let entry = self.entries.get_mut(slot as usize)?;
        if matches!(entry, Entry::Free(_)) {
            #[cfg(verus_only)]
            proof! { assert(self.entries@ =~= old(self).entries@); }
            return None;
        }
        let mut previous = Entry::Free(self.free);
        std::mem::swap(entry, &mut previous);
        match previous {
            Entry::Full(value) => {
                #[cfg(verus_only)]
                proof! {
                    release(old(self).entries@, old(self).free, slot);
                    assert(self.entries@ =~= old(self).entries@.update(slot as int, Entry::Free(old(self).free)));
                }
                self.free = Some(slot);
                Some(value)
            }
            Entry::Free(_) => None,
        }
    }

    /// All places, also free ones. The next new one gets this number.
    #[cfg_attr(verus_only, verus_spec(out => requires self.valid(), ensures out == self.size()))]
    pub(crate) fn places(&self) -> u32 {
        self.entries.len() as u32
    }
}

impl<T> Slab<T> {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().filter_map(|entry| match entry {
            Entry::Full(value) => Some(value),
            Entry::Free(_) => None,
        })
    }
}
