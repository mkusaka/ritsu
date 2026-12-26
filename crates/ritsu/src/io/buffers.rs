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
type Cache = Arc<Mutex<Vec<Vec<u8>>>>;
#[derive(Clone)]
pub struct BufferPool {
    free: Cache,
    slots: Semaphore,
}
impl BufferPool {
    pub fn new(count: usize, size: usize) -> io::Result<Self> {
        if count == 0 || size == 0 || count.checked_mul(size).is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut entries = Vec::new();
        entries.try_reserve_exact(count).map_err(io::Error::other)?;
        for _ in 0..count {
            let mut buffer = Vec::new();
            buffer.try_reserve_exact(size).map_err(io::Error::other)?;
            buffer.resize(size, 0);
            entries.push(buffer);
        }
        Ok(Self {
            free: Arc::new(Mutex::new(entries)),
            slots: Semaphore::new(count),
        })
    }
    pub fn available(&self) -> usize {
        self.slots.available_permits()
    }
    fn checkout(&self, permit: OwnedPermit) -> OwnedBuffer {
        let bytes = checkout(&mut self.free.lock().unwrap()).expect("one buffer per permit");
        OwnedBuffer {
            bytes,
            cache: self.free.clone(),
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
        &self.bytes
    }
}
impl DerefMut for OwnedBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}
impl Drop for OwnedBuffer {
    fn drop(&mut self) {
        self.bytes.fill(0);
        recycle(
            &mut self.cache.lock().unwrap(),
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
