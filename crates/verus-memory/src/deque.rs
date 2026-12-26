use super::storage::{physical, place, remove};

/// Fixed-capacity FIFO with all slots usable. Zero capacity always rejects.
pub struct Ring<T> {
    slots: Vec<Option<T>>,
    head: usize,
    len: usize,
}

impl<T> Ring<T> {
    pub fn with_capacity(capacity: usize) -> Self {
        let mut slots = Vec::with_capacity(capacity);
        slots.resize_with(capacity, || None);
        Self {
            slots,
            head: 0,
            len: 0,
        }
    }
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn index(&self, offset: usize) -> usize {
        physical(self.head, offset, self.capacity())
    }
    pub fn try_push(&mut self, item: T) -> Result<(), T> {
        if self.len == self.capacity() {
            return Err(item);
        }
        let index = self.index(self.len);
        place(&mut self.slots[index], item);
        self.len += 1;
        Ok(())
    }
    pub fn pop(&mut self) -> Option<T> {
        if self.is_empty() {
            return None;
        }
        let value = remove(&mut self.slots[self.head]);
        self.head = self.index(1);
        self.len -= 1;
        value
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
    pub fn with_capacity(capacity: usize) -> Self {
        Self(Ring::with_capacity(capacity))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn push_back(&mut self, item: T) {
        if let Err(item) = self.0.try_push(item) {
            let capacity = self.len().checked_mul(2).expect("deque overflow").max(4);
            let mut larger = Ring::with_capacity(capacity);
            while let Some(value) = self.pop_front() {
                assert!(larger.try_push(value).is_ok());
            }
            assert!(larger.try_push(item).is_ok());
            self.0 = larger;
        }
    }
    pub fn pop_front(&mut self) -> Option<T> {
        self.0.pop()
    }

    /// Steal the newest eligible job. Evaluate the predicate before
    /// mutating anything. Preserve relative order on either side.
    pub fn steal_matching(&mut self, mut eligible: impl FnMut(&T) -> bool) -> Option<T> {
        let ring = &mut self.0;
        let selected = (0..ring.len)
            .rev()
            .find(|&i| eligible(ring.slots[ring.index(i)].as_ref().unwrap()))?;
        if selected == 0 {
            return ring.pop();
        }
        let mut hole = ring.index(selected);
        let job = remove(&mut ring.slots[hole]);
        for i in selected + 1..ring.len {
            let next = ring.index(i);
            let value = remove(&mut ring.slots[next]).unwrap();
            place(&mut ring.slots[hole], value);
            hole = next;
        }
        ring.len -= 1;
        job
    }
}
