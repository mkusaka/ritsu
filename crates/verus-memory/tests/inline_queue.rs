#![cfg(all(target_has_atomic = "64", target_has_atomic = "8"))]
use std::{
    cell::Cell,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};
use verus_memory::InlineQueue;

#[test]
fn pinned_prefix_survives_both_ends_and_close() {
    let q = InlineQueue::new();
    for i in 0..InlineQueue::<u8>::CAPACITY as u8 {
        if i % 2 == 0 {
            q.try_push_local(i).unwrap();
        } else {
            q.try_push(i).unwrap();
        }
    }
    assert_eq!(q.try_push(99), Err(99));
    assert_eq!(q.try_steal_oldest(), Some(1));
    assert_eq!(q.try_steal(), Some(5));
    assert!(q.close());
    assert!(!q.close());
    assert!(q.is_closed());
    assert_eq!(q.try_push(98), Err(98));
    assert_eq!(q.try_steal(), None);
    assert_eq!(q.try_steal_oldest(), None);
    assert_eq!(q.len(), 5);
    for i in [0, 2, 3, 4, 6] {
        assert_eq!(q.try_pop(), Some(i));
    }
    assert!(q.is_empty());
}

#[test]
fn send_only_payloads_and_exact_destruction() {
    struct Token<'a>(&'a AtomicUsize, Cell<u8>);
    impl Drop for Token<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let n = AtomicUsize::new(0);
    let q = InlineQueue::new();
    thread::scope(|s| {
        s.spawn(|| {
            for i in 0..7 {
                assert!(q.try_push(Token(&n, Cell::new(i))).is_ok());
            }
        });
    });
    let rejected = q.try_push(Token(&n, Cell::new(8))).unwrap_err();
    assert_eq!(rejected.1.get(), 8);
    assert_eq!(q.try_pop().unwrap().1.get(), 0);
    assert_eq!(n.load(Ordering::Relaxed), 1);
    drop(q);
    assert_eq!(n.load(Ordering::Relaxed), 7);
    drop(rejected);
    assert_eq!(n.load(Ordering::Relaxed), 8);
}

#[test]
fn multiple_publishers_thieves_and_reuse() {
    let q = InlineQueue::new();
    let n = if cfg!(miri) { 4 } else { 2048 };
    thread::scope(|s| {
        let mut readers = vec![];
        for i in 0..3 {
            let q = &q;
            s.spawn(move || {
                for j in 0..n {
                    let mut owned = i * n + j;
                    while let Err(back) = q.try_push(owned) {
                        owned = back;
                        thread::yield_now();
                    }
                }
            });
            readers.push(s.spawn(move || {
                let mut received = vec![];
                while received.len() < n {
                    let val = match i {
                        0 => q.try_pop(),
                        1 => q.try_steal(),
                        _ => q.try_steal_oldest(),
                    };
                    if let Some(v) = val {
                        received.push(v);
                    } else {
                        thread::yield_now();
                    }
                }
                received
            }));
        }
        let mut all: Vec<_> = readers
            .into_iter()
            .flat_map(|j| j.join().unwrap())
            .collect();
        all.sort_unstable();
        assert!(all.into_iter().eq(0..3 * n));
    });
    assert!(q.is_empty());
}

#[test]
fn sealed_inline_drain_preserves_order_after_sparse_reuse() {
    use std::collections::VecDeque;
    use verus_memory::Strong;

    for pins in 0u8..128 {
        if cfg!(miri) && ![0, 1, 0x2a, 0x55, 0x7f].contains(&pins) {
            continue;
        }
        let queue = InlineQueue::new();
        let mut expected = VecDeque::new();
        for slot in 0..7 {
            let value = Strong::new(0usize);
            let pinned = pins & (1 << slot) != 0;
            if pinned {
                assert!(queue.try_push_local(value.clone()).is_ok());
            } else {
                assert!(queue.try_push(value.clone()).is_ok());
            }
            expected.push_back((value, pinned));
        }
        while let Some(i) = expected.iter().position(|(_, pinned)| !*pinned) {
            let (original, _) = expected.remove(i).unwrap();
            let taken = queue.try_steal_oldest().unwrap();
            assert!(std::ptr::eq(&*original, &*taken));
            drop(taken);
            assert_eq!(original.strong_count(), 1);
            // Reuse a hole with a clone of the same allocation, now pinned.
            assert!(queue.try_push_local(original.clone()).is_ok());
            expected.push_back((original, true));
        }
        assert!(queue.close());
        for (original, _) in expected {
            let taken = queue.try_pop().unwrap();
            assert!(std::ptr::eq(&*original, &*taken));
            drop(taken);
            assert_eq!(original.strong_count(), 1);
        }
        assert!(queue.is_empty());
    }
}
