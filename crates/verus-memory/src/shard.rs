use super::{ConcurrentSlab, Key, Lease};
use std::num::NonZeroUsize;

include!("shard_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
shard_steps!(rust_items);

/// Opaque generational key routed to one shard. Arena identity also
/// distinguishes different pools, even with the same shard count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShardedKey {
    index: usize,
    key: Key,
}

/// A collection of independently locked generational slabs. The caller
/// picks a stable affinity hint such as a worker index. No shared routing
/// counter is touched. A lease keeps only its originating shard alive.
pub struct ShardedSlab<T> {
    shards: Box<[ConcurrentSlab<T>]>,
}

impl<T> ShardedSlab<T> {
    /// Create this many empty shards.
    pub fn new(count: NonZeroUsize) -> Self {
        let shards = (0..count.get()).map(|_| ConcurrentSlab::new()).collect();
        Self { shards }
    }
    /// Number of shards.
    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }
    /// Place the value on the shard selected by hint modulo shard count.
    pub fn insert(&self, hint: usize, value: T) -> ShardedKey {
        let index = lane(hint, self.shard_count());
        let key = self.shards[index].insert(value);
        ShardedKey { index, key }
    }
    fn resolve(&self, key: ShardedKey) -> Option<&ConcurrentSlab<T>> {
        let index = route(key.index, self.shard_count())?;
        Some(&self.shards[index])
    }
    /// Take a lease on a value, unless it is retired or unknown. See
    /// [`ConcurrentSlab::acquire`].
    pub fn acquire(&self, key: ShardedKey) -> Option<Lease<T>> {
        self.resolve(key)?.acquire(key.key)
    }
    /// The callback runs after unlocking. It may access any shard.
    pub fn with<R>(&self, key: ShardedKey, f: impl FnOnce(&T) -> R) -> Option<R> {
        self.resolve(key)?.with(key.key, f)
    }
    /// Reject new lookups of this key. See [`ConcurrentSlab::retire`].
    pub fn retire(&self, key: ShardedKey) -> bool {
        self.resolve(key).is_some_and(|shard| shard.retire(key.key))
    }
    /// An independent snapshot of each shard, including retired entries
    /// with live leases. The sum can span different moments in time.
    pub fn occupied(&self) -> usize {
        self.shards.iter().map(ConcurrentSlab::occupied).sum()
    }
}
