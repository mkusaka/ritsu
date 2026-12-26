use std::{
    num::NonZeroUsize,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};
use verus_memory::ShardedSlab;

#[test]
fn foreign_and_expired_keys_never_reach_reused_storage() {
    let pool = ShardedSlab::new(NonZeroUsize::new(3).unwrap());
    let other = ShardedSlab::new(NonZeroUsize::new(1).unwrap());
    let key = pool.insert(usize::MAX, 71);
    let high = pool.insert(2, 73);
    let unrelated = other.insert(0, 79);
    assert_eq!(pool.shard_count(), 3);
    for stale in [key, high] {
        assert!(!other.retire(stale));
        assert!(other.acquire(stale).is_none());
    }
    assert!(!pool.retire(unrelated));
    assert_eq!(other.with(unrelated, |v| *v), Some(79));
    pool.with(key, |v| {
        assert_eq!(*v, 71);
        assert!(pool.retire(key));
        assert!(pool.retire(high));
        assert_eq!(pool.occupied(), 1);
    })
    .unwrap();
    assert_eq!(pool.occupied(), 0);
    let fresh = pool.insert(usize::MAX, 83);
    assert_ne!(key, fresh);
    assert!(pool.acquire(key).is_none());
    assert_eq!(*pool.acquire(fresh).unwrap(), 83);
}

#[test]
fn a_live_lease_does_not_retain_other_shards() {
    struct Probe<'a>(&'a AtomicUsize);
    impl Drop for Probe<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let drops = AtomicUsize::new(0);
    let pool = ShardedSlab::new(NonZeroUsize::new(4).unwrap());
    let key = pool.insert(0, Probe(&drops));
    let lease = pool.acquire(key).unwrap();
    for i in 1..4 {
        pool.insert(i, Probe(&drops));
    }
    drop(pool);
    assert_eq!(drops.load(Ordering::Relaxed), 3);
    drop(lease);
    assert_eq!(drops.load(Ordering::Relaxed), 4);
}

#[test]
fn parallel_reuse_and_remote_lease_release() {
    let pool = ShardedSlab::new(NonZeroUsize::new(2).unwrap());
    let n = if cfg!(miri) { 3 } else { 1024 };
    thread::scope(|s| {
        let mut remote = vec![];
        for worker in 0..4 {
            let pool = &pool;
            remote.push(s.spawn(move || {
                let mut last = None;
                for i in 0..n {
                    let k = pool.insert(worker, (worker, i));
                    last = pool.acquire(k);
                    assert!(pool.retire(k));
                    assert!(pool.acquire(k).is_none());
                }
                last.unwrap()
            }));
        }
        let leases: Vec<_> = remote.into_iter().map(|j| j.join().unwrap()).collect();
        assert_eq!(pool.occupied(), 4);
        for (worker, v) in leases.into_iter().enumerate() {
            assert_eq!(*v, (worker, n - 1));
        }
    });
    assert_eq!(pool.occupied(), 0);
}
