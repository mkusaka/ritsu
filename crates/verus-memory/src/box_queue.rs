use super::sync::atomic::{AtomicPtr, AtomicU64, AtomicU8, Ordering};
use std::{marker::PhantomData, ptr};
include!("ticket_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
ticket_steps!(rust_items);
include!("box_steps.rs");
box_steps!(rust_items);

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
        let previous = self.value.swap(Box::into_raw(value), Ordering::AcqRel);
        assert!(previous.is_null(), "slot must be reserved exclusively");
    }

    #[allow(unsafe_code)]
    fn take(&self) -> Option<Box<T>> {
        let value = self.value.swap(ptr::null_mut(), Ordering::AcqRel);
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

/// Bounded MPMC handoff of owned boxes. An operation never waits for a
/// suspended peer. In-flight pushes and pops count against capacity.
/// The caller controls allocation and destruction outside the operation.
pub struct BoxQueue<T> {
    free: AtomicU8,
    fifo: AtomicU64,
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
            fifo: AtomicU64::new(0),
            cells: std::array::from_fn(|_| Cell::new()),
        }
    }
    fn reserve(&self) -> Option<usize> {
        let mut bits = self.free.load(Ordering::Relaxed);
        while bits != 0 {
            let (index, remaining) = select(bits);
            match self
                .free
                .compare_exchange(bits, remaining, Ordering::Acquire, Ordering::Relaxed)
            {
                Ok(_) => return Some(index as usize),
                Err(actual) => bits = actual,
            }
        }
        None
    }
    // One successful CAS publishes or claims an entire ticket. No producer
    // reserves a position in the FIFO before its payload is initialized.
    fn apply(&self, step: impl Fn([u8; 8]) -> [u8; 8]) -> [u8; 8] {
        let mut current = self.fifo.load(Ordering::Acquire);
        loop {
            let before = current.to_le_bytes();
            let next = u64::from_le_bytes(step(before));
            if next == current {
                return before;
            }
            match self
                .fifo
                .compare_exchange(current, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return before,
                Err(actual) => current = actual,
            }
        }
    }
    /// Return the original allocation if every slot is occupied or claimed.
    pub fn try_push(&self, value: Box<T>) -> Result<(), Box<T>> {
        let Some(index) = self.reserve() else {
            return Err(value);
        };
        self.cells[index].store(value);
        let previous = self.apply(|b| append(b, index as u8));
        assert!(previous[7] < 7);
        Ok(())
    }
    /// Claim the oldest published payload. Empty excludes pending publications.
    pub fn try_pop(&self) -> Option<Box<T>> {
        let previous = self.apply(remove);
        if previous[7] == 0 {
            return None;
        }
        let index = previous[0] as usize;
        let value = self.cells[index]
            .take()
            .expect("ticket requires initialized value");
        self.free.fetch_or(released(index as u8), Ordering::Release);
        Some(value)
    }
}
