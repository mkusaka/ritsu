use super::storage::{physical, place, remove};

include!("ring_steps.rs");
macro_rules! ring_rust {
    ($($i:item)*) => { $($i)* };
}
ring_steps!(ring_rust);
include!("steal_steps.rs");
steal_steps!(ring_rust);
include!("erase_steps.rs");
erase_steps!(ring_rust);
include!("prefix_steps.rs");
prefix_steps!(ring_rust);
include!("grow_steps.rs");
grow_steps!(ring_rust);

/// Fixed-capacity FIFO with all slots usable. Zero capacity always rejects.
pub struct Ring<T> {
    slots: Vec<Option<T>>,
    head: usize,
    len: usize,
}

impl<T> Ring<T> {
    /// Create an empty ring with exactly this many slots.
    pub fn with_capacity(capacity: usize) -> Self {
        let mut slots = Vec::with_capacity(capacity);
        slots.resize_with(capacity, || None);
        Self {
            slots,
            head: 0,
            len: 0,
        }
    }
    /// Number of slots.
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }
    /// Number of stored items.
    pub fn len(&self) -> usize {
        self.len
    }
    /// Whether the ring stores nothing.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Append an item, or return it if the ring is full.
    pub fn try_push(&mut self, item: T) -> Result<(), T> {
        push_slot(&mut self.slots, self.head, &mut self.len, item)
    }
    /// Remove the oldest item.
    pub fn pop(&mut self) -> Option<T> {
        pop_slot(&mut self.slots, &mut self.head, &mut self.len)
    }
}

/// Growable admission deque. The caller serializes ownership changes,
/// including transfer between the victim and thief. No internal locks.
pub struct StealDeque<T>(Ring<T>);

impl<T> Default for StealDeque<T> {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}

impl<T> StealDeque<T> {
    /// Create an empty deque with room for this many items before it grows.
    pub fn with_capacity(capacity: usize) -> Self {
        Self(Ring::with_capacity(capacity))
    }
    /// Number of stored items.
    pub fn len(&self) -> usize {
        self.0.len()
    }
    /// Whether the deque stores nothing.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Append an item, doubling the storage when it is full.
    pub fn push_back(&mut self, item: T) {
        append_or_grow!(
            self.0.try_push(item),
            item,
            self.len(),
            capacity,
            panic!("deque overflow"),
            {
                let mut larger = Ring::with_capacity(capacity);
                larger.len = grow_and_push(&mut self.0.slots, self.0.head, &mut larger.slots, item);
                self.0 = larger;
            },
        );
    }
    /// Remove the oldest item.
    pub fn pop_front(&mut self) -> Option<T> {
        self.0.pop()
    }

    /// Steal the newest eligible job. Evaluate the predicate before
    /// mutating anything. Preserve relative order on either side.
    pub fn steal_matching(&mut self, mut eligible: impl FnMut(&T) -> bool) -> Option<T> {
        let ring = &mut self.0;
        let selected = newest_slot(&ring.slots, ring.head, ring.len, &mut eligible)?;
        remove_selected!(
            selected,
            ring.len,
            ring.pop(),
            erase_prefix(&mut ring.slots, &mut ring.head, &mut ring.len, selected),
            erase_slot(&mut ring.slots, ring.head, &mut ring.len, selected),
        )
    }
}

// No allocated vector can have this index for a nonzero-sized Link.
const END: usize = usize::MAX;
include!("admission_steps.rs");
macro_rules! admission_rust {
    ($($i:item)*) => { $($i)* };
}
admission_steps!(admission_rust);

include!("admission_links.rs");
admission_links!(admission_rust);

impl<T> Default for AdmissionDeque<T> {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}
impl<T> AdmissionDeque<T> {
    /// Create an empty deque with room for this many items before it grows.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            cells: Vec::with_capacity(capacity),
            head: END,
            tail: END,
            newest: END,
            free: END,
            movable: 0,
            len: 0,
        }
    }
    /// Number of stored items, movable or not.
    pub fn len(&self) -> usize {
        self.len
    }
    /// Whether the deque stores nothing.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}
