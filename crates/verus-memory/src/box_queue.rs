use super::sync::atomic::{AtomicPtr, AtomicU64, AtomicU8, Ordering};
use std::{marker::PhantomData, ptr};
include!("queue_orders.rs");
include!("box_extract.rs");
include!("transport_close.rs");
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
        let (_, vacant) = box_install!(box_swap!(put self.value, Box::into_raw(value)));
        assert!(vacant, "slot must be reserved exclusively");
    }

    #[allow(unsafe_code)]
    fn take(&self) -> Option<Box<T>> {
        let value = box_swap!(take self.value, T);
        // SAFETY: the only non-null writes are Box::into_raw above. No
        // reference is kept, the pointer never escapes, and only this
        // destructive swap may reconstruct the box. The AcqRel exchange
        // acquires the initialized allocation. There is no dereference
        // before taking ownership, even for equal ZST pointer addresses.
        box_extract!(value, unsafe { Box::from_raw(value) })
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
    /// Maximum number of queued tickets.
    pub const CAPACITY: usize = 7;
    /// Create an empty, open queue.
    pub fn new() -> Self {
        Self(AtomicU64::new(0))
    }
    /// Select the lowest free slot and return (ID, remaining free bits).
    /// An empty mask or a bit outside the seven slots returns None.
    /// This pure decision grants no rights until a successful reservation CAS.
    #[inline]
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
        queue_atomic!(observe self.0).to_le_bytes()[7]
    }
    /// Number of queued tickets at the time of the call.
    pub fn len(&self) -> usize {
        (self.snapshot() & 7) as usize
    }
    /// Whether no ticket was queued at the time of the call.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Whether pushes and steals are rejected.
    pub fn is_closed(&self) -> bool {
        self.snapshot() >= 8
    }
    /// Snapshot only. A concurrent claim or close may revoke this opportunity.
    pub fn has_movable(&self) -> bool {
        victim(queue_atomic!(observe self.0).to_le_bytes()).is_some()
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
        let mut current = queue_atomic!(observe self.0);
        loop {
            let (next, result) = step(current);
            let attempt = index_attempt!(
                current,
                next,
                result,
                queue_atomic!(commit self.0, current, next)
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

// Both transports hand off an exclusively reserved cell through an
// IndexQueue ticket. There is no cell access on a speculative snapshot.
pub(super) trait Transfer: Default {
    type Value;
    fn place(&self, value: Self::Value);
    fn remove(&self) -> Option<Self::Value>;
}
impl<T> Default for Cell<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> Transfer for Cell<T> {
    type Value = Box<T>;
    fn place(&self, value: Self::Value) {
        self.store(value);
    }
    fn remove(&self) -> Option<Self::Value> {
        self.take()
    }
}

pub(super) struct Transport<C> {
    free: AtomicU8,
    pub(super) fifo: IndexQueue,
    cells: [C; 7],
}

impl<C: Transfer> Transport<C> {
    pub(super) fn new() -> Self {
        Self {
            free: AtomicU8::new(127),
            fifo: IndexQueue::new(),
            cells: std::array::from_fn(|_| C::default()),
        }
    }
    pub(super) fn close(&self) -> bool {
        close_transport!(
            self.fifo.close(),
            bit,
            queue_atomic!(release self.free, bit)
        )
    }
    fn reserve(&self) -> Option<usize> {
        let mut bits = queue_atomic!(available self.free);
        while let Some((index, remaining)) = IndexQueue::reserve_mask(bits) {
            let attempt = queue_atomic!(reserve self.free, bits, remaining);
            if refresh_word!(bits, attempt).is_some() {
                return Some(index as usize);
            }
        }
        None
    }
    pub(super) fn push(&self, value: C::Value, local: bool) -> Result<(), C::Value> {
        let Some(index) = self.reserve() else {
            return Err(value);
        };
        self.cells[index].place(value);
        if self.fifo.push(index as u8, local).is_err() {
            // A close can beat publication. No ticket escaped. This
            // reservation still exclusively owns the unpublished value.
            return Err(self.release(index));
        }
        Ok(())
    }
    pub(super) fn release(&self, index: usize) -> C::Value {
        release_transport!(
            self.cells[index]
                .remove()
                .expect("ticket requires initialized value"),
            queue_atomic!(release self.free, IndexQueue::release_mask(index as u8))
        )
    }
}

/// Bounded MPMC handoff of owned boxes. An operation never waits for a
/// suspended peer. In-flight pushes and pops count against capacity.
/// The caller controls allocation and destruction outside the operation.
pub struct BoxQueue<T>(Transport<Cell<T>>);
include!("transport_api.rs");
transport_api!(BoxQueue, Box<T>);
