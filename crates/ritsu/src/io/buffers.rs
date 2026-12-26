//! Fixed-size initialized buffers. The permit outlives the free-list update.
use crate::primitives::{OwnedPermit, Semaphore};
use std::{
    io,
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex},
};

include!("buffer_pool_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
pool_steps!(rust_items);
clear_steps!(rust_items);
include!("alignment_steps.rs");
alignment_steps!(rust_items);
struct Storage {
    free: Mutex<Vec<Vec<u8>>>,
    size: usize,
}
type Cache = Arc<Storage>;
#[derive(Clone)]
pub struct BufferPool {
    cache: Cache,
    slots: Semaphore,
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
                free: Mutex::new(entries),
                size,
            }),
            slots: Semaphore::new(count),
        })
    }
    pub fn available(&self) -> usize {
        self.slots.available_permits()
    }
    fn checkout(&self, permit: OwnedPermit) -> OwnedBuffer {
        let bytes = checkout(&mut self.cache.free.lock().unwrap()).expect("one buffer per permit");
        OwnedBuffer {
            bytes,
            cache: self.cache.clone(),
            _permit: permit,
        }
    }
    pub fn try_acquire(&self) -> Option<OwnedBuffer> {
        Some(self.checkout(self.slots.try_acquire()?))
    }
    pub async fn acquire(&self) -> OwnedBuffer {
        crate::coop::checkpoint().await;
        self.checkout(self.slots.acquire().await)
    }
}
/// Unique, initialized byte storage. The last owner returns the allocation
/// on drop, even if the operation was abandoned before its first poll.
pub struct OwnedBuffer {
    bytes: Vec<u8>,
    cache: Cache,
    _permit: OwnedPermit,
}
impl Deref for OwnedBuffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes[self.bytes.len() - self.cache.size..]
    }
}
impl DerefMut for OwnedBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        let start = self.bytes.len() - self.cache.size;
        &mut self.bytes[start..]
    }
}
impl Drop for OwnedBuffer {
    fn drop(&mut self) {
        clear_bytes(&mut self.bytes);
        recycle(
            &mut self.cache.free.lock().unwrap(),
            std::mem::take(&mut self.bytes),
        );
        // The guard is gone before automatic field drop wakes a waiter.
    }
}

impl std::fmt::Debug for OwnedBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnedBuffer")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}
