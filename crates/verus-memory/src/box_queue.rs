use super::sync::atomic::{AtomicPtr, AtomicU64, AtomicU8, Ordering};
use std::{marker::PhantomData, ptr};
include!("queue_orders.rs");
ticket_orderings!(rust_ticket_orderings);
macro_rules! rust_box_orderings {
    ($swap:ident, $load:ident, $claim:ident, $return_id:ident) => {
        const EXCHANGE: Ordering = Ordering::$swap;
        const MASK_READ: Ordering = Ordering::$load;
        const RESERVE: Ordering = Ordering::$claim;
        const RECLAIM: Ordering = Ordering::$return_id;
    };
}
box_orderings!(rust_box_orderings);

include!("ticket_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
ticket_steps!(rust_items);
include!("index_steps.rs");
index_steps!(rust_items);
include!("packed_steps.rs");
packed_steps!(rust_items);
include!("oldest_steps.rs");
oldest_steps!(rust_items);
include!("splice_steps.rs");
splice_steps!(rust_items);
include!("box_steps.rs");
box_steps!(rust_items);
mask_steps!(rust_items);

/// Unique ownership of zero or one allocation. Keep AtomicPtr private.
/// The marker requires T: Send to send or share this cell, including
/// when clients only exchange a shared reference to the queue.
struct Cell<T> {
    value: AtomicPtr<T>,
    owner: PhantomData<std::sync::Mutex<T>>,
}

impl<T> Cell<T> {
    fn new() -> Self {
        Self {
            value: AtomicPtr::new(ptr::null_mut()),
            owner: PhantomData,
        }
    }

    fn store(&self, value: Box<T>) {
        let previous = self.value.swap(Box::into_raw(value), EXCHANGE);
        assert!(previous.is_null(), "slot must be reserved exclusively");
    }

    #[allow(unsafe_code)]
    fn take(&self) -> Option<Box<T>> {
        let value = self.value.swap(ptr::null_mut(), EXCHANGE);
        if value.is_null() {
            return None;
        }
        // SAFETY: the only non-null writes are Box::into_raw above. No
        // reference is kept, the pointer never escapes, and only this
        // destructive swap may reconstruct the box. The AcqRel exchange
        // acquires the initialized allocation. There is no dereference
        // before taking ownership, even for equal ZST pointer addresses.
        Some(unsafe { Box::from_raw(value) })
    }
}

impl<T> Drop for Cell<T> {
    fn drop(&mut self) {
        drop(self.take());
    }
}

/// A bounded work-stealing deque of seven independent ticket bytes.
/// The caller owns slot identity and uniqueness. Equal tickets are
/// allowed. Admission accepts only IDs below 128. Atomic snapshots do
/// not reserve a future push or claim.
pub struct IndexQueue(AtomicU64);
impl Default for IndexQueue {
    fn default() -> Self {
        Self::new()
    }
}
impl IndexQueue {
    pub const CAPACITY: usize = 7;
    pub fn new() -> Self {
        Self(AtomicU64::new(0))
    }
    /// Select the lowest free slot and return (ID, remaining free bits).
    /// An empty mask or a bit outside the seven slots returns None.
    /// This pure decision grants no rights until a successful reservation CAS.
    pub fn reserve_mask(bits: u8) -> Option<(u8, u8)> {
        reserve_mask(bits)
    }
    /// Bit to OR into the free mask after retiring the exclusive slot.
    /// Panics when the ID is outside the seven-slot pool.
    pub fn release_mask(index: u8) -> u8 {
        assert!(index < 7);
        released(index)
    }
    fn snapshot(&self) -> u8 {
        self.0.load(SNAPSHOT).to_le_bytes()[7]
    }
    pub fn len(&self) -> usize {
        (self.snapshot() & 7) as usize
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn is_closed(&self) -> bool {
        self.snapshot() >= 8
    }
    /// Snapshot only. A concurrent claim or close may revoke this opportunity.
    pub fn has_movable(&self) -> bool {
        victim(self.0.load(SNAPSHOT).to_le_bytes()).is_some()
    }
    // No pointers or payload reads before a successful claim. ABA of
    // the complete word merely selects the current occupant at that CAS.
    fn apply<R>(&self, step: impl Fn([u8; 8]) -> ([u8; 8], R)) -> R {
        self.apply_word(|word| {
            let (after, result) = step(word.to_le_bytes());
            (u64::from_le_bytes(after), result)
        })
    }
    fn apply_word<R>(&self, step: impl Fn(u64) -> (u64, R)) -> R {
        let mut current = self.0.load(SNAPSHOT);
        loop {
            let (next, result) = step(current);
            let attempt = index_attempt!(
                current,
                next,
                result,
                self.0.compare_exchange(current, next, COMMIT, REFRESH)
            );
            if let Some(answer) = refresh_word!(current, attempt) {
                return answer;
            }
        }
    }
    fn push(&self, id: u8, local: bool) -> Result<(), u8> {
        if self.apply_word(|word| push_word(word, id, local)) {
            Ok(())
        } else {
            Err(id)
        }
    }
    /// Publish a stealable ticket. Full, closed or invalid returns the input.
    pub fn try_push(&self, id: u8) -> Result<(), u8> {
        self.push(id, false)
    }
    /// Publish a ticket that only try_pop can consume.
    pub fn try_push_local(&self, id: u8) -> Result<(), u8> {
        self.push(id, true)
    }
    /// Take the oldest published ticket, including after closure.
    pub fn try_pop(&self) -> Option<u8> {
        self.apply_word(pop_word)
    }
    /// Take the newest movable ticket. Never steal after closure.
    pub fn try_steal(&self) -> Option<u8> {
        self.apply_word(|word| steal_word(word, word.to_le_bytes(), false))
    }
    /// Claim the oldest movable ticket before closure, skipping pinned work.
    pub fn try_steal_oldest(&self) -> Option<u8> {
        self.apply_word(|word| steal_word(word, word.to_le_bytes(), true))
    }
    /// Stop publication and stealing. Returns true on the first close.
    /// Work already claimed still belongs to the successful caller.
    pub fn close(&self) -> bool {
        self.apply(|b| (seal(b), b[7] < 8))
    }
}

/// Bounded MPMC handoff of owned boxes. An operation never waits for a
/// suspended peer. In-flight pushes and pops count against capacity.
/// The caller controls allocation and destruction outside the operation.
pub struct BoxQueue<T> {
    free: AtomicU8,
    fifo: IndexQueue,
    cells: [Cell<T>; 7],
}
impl<T> Default for BoxQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> BoxQueue<T> {
    pub const CAPACITY: usize = 7;
    pub fn new() -> Self {
        Self {
            free: AtomicU8::new(127),
            fifo: IndexQueue::new(),
            cells: std::array::from_fn(|_| Cell::new()),
        }
    }
    fn reserve(&self) -> Option<usize> {
        let mut bits = self.free.load(MASK_READ);
        while let Some((index, remaining)) = IndexQueue::reserve_mask(bits) {
            match self
                .free
                .compare_exchange(bits, remaining, RESERVE, MASK_READ)
            {
                Ok(_) => return Some(index as usize),
                Err(actual) => bits = actual,
            }
        }
        None
    }
    fn push(&self, value: Box<T>, local: bool) -> Result<(), Box<T>> {
        let Some(index) = self.reserve() else {
            return Err(value);
        };
        self.cells[index].store(value);
        if self.fifo.push(index as u8, local).is_err() {
            // A close can beat publication. No ticket escaped. This
            // reservation still exclusively owns the unpublished box.
            return Err(self.release(index));
        }
        Ok(())
    }
    fn release(&self, index: usize) -> Box<T> {
        let value = self.cells[index]
            .take()
            .expect("ticket requires initialized value");
        self.free
            .fetch_or(IndexQueue::release_mask(index as u8), RECLAIM);
        value
    }
    /// Rejection returns the original allocation, including a racing close.
    pub fn try_push(&self, value: Box<T>) -> Result<(), Box<T>> {
        self.push(value, false)
    }
    /// This box can be removed only by try_pop or queue destruction.
    pub fn try_push_local(&self, value: Box<T>) -> Result<(), Box<T>> {
        self.push(value, true)
    }
    /// Claim the oldest published payload. Empty excludes pending publications.
    pub fn try_pop(&self) -> Option<Box<T>> {
        self.fifo.try_pop().map(|i| self.release(i as usize))
    }
    /// Claim the newest movable payload before closure.
    pub fn try_steal(&self) -> Option<Box<T>> {
        self.fifo.try_steal().map(|i| self.release(i as usize))
    }
    /// Claim the oldest movable payload before closure.
    pub fn try_steal_oldest(&self) -> Option<Box<T>> {
        self.fifo
            .try_steal_oldest()
            .map(|i| self.release(i as usize))
    }
    /// Stop publishing and stealing. Remaining boxes may be drained by try_pop.
    pub fn close(&self) -> bool {
        self.fifo.close()
    }
    pub fn is_closed(&self) -> bool {
        self.fifo.is_closed()
    }
    /// A snapshot counting published boxes only.
    pub fn len(&self) -> usize {
        self.fifo.len()
    }
    pub fn is_empty(&self) -> bool {
        self.fifo.is_empty()
    }
}
