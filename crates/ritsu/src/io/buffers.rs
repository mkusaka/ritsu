//! Fixed-size initialized buffers. One lock covers the free list and FIFO grants.
use crate::primitives::{retire_observer, wake_selected, Ticket, Tickets};
use std::{
    future::poll_fn,
    io,
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex},
    task::Poll,
};

include!("buffer_pool_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
pool_steps!(rust_items);
clear_steps!(rust_items);
include!("alignment_steps.rs");
alignment_steps!(rust_items);
include!("window_steps.rs");
window_steps!(rust_items);
struct Inventory {
    entries: Vec<Vec<u8>>,
    free: usize,
    queue: Tickets,
}
struct Storage {
    state: Mutex<Inventory>,
    size: usize,
}
type Cache = Arc<Storage>;
#[derive(Clone)]
pub struct BufferPool {
    cache: Cache,
}
impl BufferPool {
    pub fn new(count: usize, size: usize) -> io::Result<Self> {
        Self::new_aligned(count, size, 1)
    }
    /// Each exposed slice has exactly size bytes and starts at a multiple
    /// of alignment. Offset and transfer-length limits depend on the file.
    pub fn new_aligned(count: usize, size: usize, alignment: usize) -> io::Result<Self> {
        let capacity = allocation_size(size, alignment).ok_or(io::ErrorKind::InvalidInput)?;
        if count == 0 || !alignment.is_power_of_two() || count.checked_mul(capacity).is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut entries = Vec::new();
        entries.try_reserve_exact(count).map_err(io::Error::other)?;
        for _ in 0..count {
            let mut buffer = Vec::<u8>::new();
            buffer
                .try_reserve_exact(capacity)
                .map_err(io::Error::other)?;
            // Reserve the worst-case padding before observing the pointer.
            // No later operation changes the allocation.
            let begin = align_start(buffer.as_ptr().addr(), alignment);
            buffer.resize(begin + size, 0);
            entries.push(buffer);
        }
        Ok(Self {
            cache: Arc::new(Storage {
                state: Mutex::new(Inventory {
                    entries,
                    free: count,
                    queue: Tickets::default(),
                }),
                size,
            }),
        })
    }
    pub fn available(&self) -> usize {
        self.cache.state.lock().unwrap().free
    }
    fn checkout(&self, state: &mut Inventory) -> OwnedBuffer {
        let bytes = checkout(&mut state.entries).expect("one buffer per permit");
        OwnedBuffer {
            bytes,
            cache: self.cache.clone(),
        }
    }
    pub fn try_acquire(&self) -> Option<OwnedBuffer> {
        let mut state = self.cache.state.lock().unwrap();
        Tickets::take_credit(&mut state.free).then(|| self.checkout(&mut state))
    }
    pub async fn acquire(&self) -> OwnedBuffer {
        crate::coop::checkpoint().await;
        if let Some(buffer) = self.try_acquire() {
            return buffer;
        }
        let mut waiter = Waiter {
            pool: self,
            ticket: None,
        };
        poll_fn(|cx| {
            let next = cx.waker().clone();
            let mut state = self.cache.state.lock().unwrap();
            let Inventory { free, queue, .. } = &mut *state;
            let (ready, old) = queue.claim_credit(&mut waiter.ticket, free, next);
            let result = if ready {
                Poll::Ready(self.checkout(&mut state))
            } else {
                Poll::Pending
            };
            drop(state);
            // If observer destruction unwinds, result owns any popped allocation.
            retire_observer(old);
            result
        })
        .await
    }
}
struct Waiter<'a> {
    pool: &'a BufferPool,
    ticket: Option<Ticket>,
}
impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        if self.ticket.is_none() {
            return;
        }
        let mut state = self.pool.cache.state.lock().unwrap();
        let Inventory { free, queue, .. } = &mut *state;
        let (old, wake) = queue.abandon_credit(&mut self.ticket, free);
        drop(state);
        retire_observer(old);
        if let Some(w) = wake {
            wake_selected(w);
        }
    }
}
/// Unique, initialized byte storage. The last owner returns the allocation
/// on drop, even if the operation was abandoned before its first poll.
pub struct OwnedBuffer {
    bytes: Vec<u8>,
    cache: Cache,
}
impl Deref for OwnedBuffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes[window_start(self.bytes.len(), self.cache.size)..]
    }
}
impl DerefMut for OwnedBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        let start = window_start(self.bytes.len(), self.cache.size);
        &mut self.bytes[start..]
    }
}
impl Drop for OwnedBuffer {
    fn drop(&mut self) {
        clear_bytes(&mut self.bytes);
        let mut state = self.cache.state.lock().unwrap();
        let Inventory {
            entries,
            free,
            queue,
        } = &mut *state;
        recycle(entries, std::mem::take(&mut self.bytes));
        let wake = queue.return_credit(free);
        drop(state);
        if let Some(w) = wake {
            wake_selected(w);
        }
    }
}

impl std::fmt::Debug for OwnedBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnedBuffer")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}
