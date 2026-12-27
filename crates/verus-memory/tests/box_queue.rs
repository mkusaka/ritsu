#![cfg(target_has_atomic = "64")]
use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
};
use verus_memory::BoxQueue;
struct Probe(Arc<AtomicUsize>);
impl Drop for Probe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}
#[test]
fn full_and_shutdown_preserve_ownership() {
    let count = Arc::new(AtomicUsize::new(0));
    let q = BoxQueue::new();
    for _ in 0..7 {
        assert!(q.try_push(Box::new(Probe(count.clone()))).is_ok());
    }
    let last = Box::new(Probe(count.clone()));
    let identity = std::ptr::from_ref(last.as_ref());
    let returned = q.try_push(last).unwrap_err();
    assert_eq!(identity, std::ptr::from_ref(returned.as_ref()));
    drop(returned);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    drop(q);
    assert_eq!(count.load(Ordering::Relaxed), 8);
}
#[test]
fn zst_and_send_only_payloads() {
    let unit = BoxQueue::new();
    for _ in 0..7 {
        unit.try_push(Box::new(())).unwrap();
    }
    for _ in 0..7 {
        assert!(unit.try_pop().is_some());
    }
    let q = BoxQueue::new();
    thread::scope(|scope| {
        scope.spawn(|| q.try_push(Box::new(Cell::new(4))).unwrap());
    });
    assert_eq!(q.try_pop().unwrap().get(), 4);
}
#[test]
fn concurrent_recycling_with_multiple_consumers() {
    let q = BoxQueue::new();
    let n = if cfg!(miri) { 4 } else { 1024 };
    thread::scope(|scope| {
        let mut consumers = Vec::new();
        for k in 0..3 {
            let queue = &q;
            scope.spawn(move || {
                for i in 0..n {
                    let mut b = Box::new(i + k * n);
                    while let Err(value) = queue.try_push(b) {
                        b = value;
                        thread::yield_now();
                    }
                }
            });
            consumers.push(scope.spawn(|| {
                let mut received = vec![];
                while received.len() < n {
                    if let Some(b) = q.try_pop() {
                        received.push(*b);
                    } else {
                        thread::yield_now();
                    }
                }
                received
            }));
        }
        let mut result: Vec<_> = consumers
            .into_iter()
            .flat_map(|j| j.join().unwrap())
            .collect();
        result.sort_unstable();
        assert_eq!(result, (0..n * 3).collect::<Vec<_>>());
    });
    assert!(q.try_pop().is_none());
}

#[test]
fn arbitrary_affinity_histories_match_a_reference_deque() {
    use std::collections::VecDeque;
    use verus_memory::IndexQueue;
    let mut seed = 42u32;
    for _ in 0..if cfg!(miri) { 2 } else { 200 } {
        let raw = IndexQueue::default();
        let boxed = BoxQueue::new();
        let mut reference = VecDeque::new();
        for _ in 0..if cfg!(miri) { 40 } else { 512 } {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let item = (seed >> 11) as u8 & 127;
            match seed >> 29 {
                branch @ 0..=4 => {
                    let pinned = branch < 2;
                    let ticket = if pinned {
                        raw.try_push_local(item)
                    } else {
                        raw.try_push(item)
                    };
                    let payload = if pinned {
                        boxed.try_push_local(Box::new(item))
                    } else {
                        boxed.try_push(Box::new(item))
                    };
                    if reference.len() == IndexQueue::CAPACITY {
                        assert_eq!(ticket, Err(item));
                        assert_eq!(payload, Err(Box::new(item)));
                    } else {
                        ticket.unwrap();
                        payload.unwrap();
                        reference.push_back((item, pinned));
                    }
                }
                5 => {
                    let expected = reference.pop_front().map(|entry| entry.0);
                    assert_eq!(raw.try_pop(), expected);
                    assert_eq!(boxed.try_pop().map(|b| *b), expected);
                }
                6 => {
                    let expected = reference
                        .iter()
                        .position(|entry| !entry.1)
                        .map(|i| reference.remove(i).unwrap().0);
                    assert_eq!(raw.try_steal_oldest(), expected);
                    assert_eq!(boxed.try_steal_oldest().map(|b| *b), expected);
                }
                _ => {
                    let expected = reference
                        .iter()
                        .rposition(|entry| !entry.1)
                        .map(|i| reference.remove(i).unwrap().0);
                    assert_eq!(raw.try_steal(), expected);
                    assert_eq!(boxed.try_steal().map(|b| *b), expected);
                }
            }
            assert_eq!(raw.len(), reference.len());
            assert_eq!(raw.has_movable(), reference.iter().any(|entry| !entry.1));
            assert_eq!(boxed.len(), reference.len());
            assert_eq!(raw.try_push(128), Err(128));
            assert_eq!(raw.try_push_local(255), Err(255));
        }
        assert!(raw.close() && boxed.close());
        assert!(!raw.close() && !boxed.close());
        assert!(raw.is_closed() && boxed.is_closed());
        assert!(!raw.has_movable());
        assert!(raw.try_steal().is_none() && boxed.try_steal().is_none());
        assert!(raw.try_steal_oldest().is_none() && boxed.try_steal_oldest().is_none());
        assert!(raw.try_push(1).is_err());
        let rejected = Box::new(2u8);
        let ptr = std::ptr::from_ref(rejected.as_ref());
        let same = boxed.try_push_local(rejected).unwrap_err();
        assert_eq!(ptr, std::ptr::from_ref(same.as_ref()));
        for (item, _) in reference {
            assert_eq!(raw.try_pop(), Some(item));
            assert_eq!(boxed.try_pop(), Some(Box::new(item)));
        }
        assert!(boxed.is_empty() && raw.is_empty());
    }
}

#[test]
fn masks_select_each_free_id_once() {
    use verus_memory::IndexQueue;
    for initial in 0u8..=255 {
        let mut bits = initial;
        if bits >= 128 {
            assert!(IndexQueue::reserve_mask(bits).is_none());
            continue;
        }
        let mut returned = 0;
        while let Some((id, next)) = IndexQueue::reserve_mask(bits) {
            assert_eq!(id as u32, bits.trailing_zeros());
            let bit = IndexQueue::release_mask(id);
            assert_eq!(returned & bit, 0);
            assert_eq!(next, bits ^ bit);
            returned |= bit;
            bits = next;
        }
        assert_eq!(bits, 0);
        assert_eq!(returned, initial);
    }
}

#[test]
fn equal_zst_addresses_keep_independent_drop_rights() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    #[repr(align(4096))]
    struct Marker;
    impl Drop for Marker {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }
    let queue = Arc::new(BoxQueue::new());
    assert!(queue.try_push_local(Box::new(Marker)).is_ok());
    for _ in 1..7 {
        assert!(queue.try_push(Box::new(Marker)).is_ok());
    }
    let remote = queue.clone();
    let thief = thread::spawn(move || remote.try_steal().unwrap());
    let oldest = queue.try_pop().unwrap();
    let stolen = thief.join().unwrap();
    assert_eq!(std::mem::size_of_val(&*oldest), 0);
    assert_eq!(std::ptr::from_ref(&*oldest), std::ptr::from_ref(&*stolen));
    assert!(queue.try_push(stolen).is_ok());
    drop(queue);
    assert_eq!(DROPS.load(Ordering::Relaxed), 6);
    drop(oldest);
    assert_eq!(DROPS.load(Ordering::Relaxed), 7);
}

#[test]
fn unwinding_drop_still_destroys_every_other_box_once() {
    struct Job<'a> {
        drops: &'a AtomicUsize,
        fail: bool,
    }
    impl Drop for Job<'_> {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
            if self.fail {
                panic!("one destructor failed");
            }
        }
    }
    for failure in 0..7 {
        let drops = [const { AtomicUsize::new(0) }; 7];
        let queue = BoxQueue::new();
        for (i, count) in drops.iter().enumerate() {
            let job = Job {
                drops: count,
                fail: i == failure,
            };
            assert!(queue.try_push(Box::new(job)).is_ok());
        }
        let result = std::panic::catch_unwind(|| drop(queue));
        let payload = result.unwrap_err();
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"one destructor failed")
        );
        assert!(drops.iter().all(|count| count.load(Ordering::Relaxed) == 1));
    }
}

#[test]
fn exclusive_destruction_matches_every_sparse_layout() {
    use std::cell::RefCell;

    struct Record<'a>(usize, &'a RefCell<Vec<usize>>);
    impl Drop for Record<'_> {
        fn drop(&mut self) {
            self.1.borrow_mut().push(self.0);
        }
    }

    // First fill every slot. Selectively steal movable entries to leave
    // each possible subset pinned, then optionally reuse the first hole.
    for pinned in 0u8..128 {
        for reuse in [false, true] {
            let log = RefCell::new(Vec::new());
            let queue = BoxQueue::new();
            let mut expected = [None; 7];
            for (id, slot) in expected.iter_mut().enumerate() {
                let value = Box::new(Record(id, &log));
                if pinned & (1 << id) == 0 {
                    assert!(queue.try_push(value).is_ok());
                } else {
                    assert!(queue.try_push_local(value).is_ok());
                    *slot = Some(id);
                }
            }
            let mut removed = Vec::new();
            for (id, value) in expected.iter().enumerate() {
                if value.is_none() {
                    let item = queue.try_steal_oldest().unwrap();
                    assert_eq!(item.0, id);
                    removed.push(item);
                }
            }
            assert!(queue.try_steal().is_none());
            if reuse {
                if let Some(slot) = expected.iter_mut().find(|slot| slot.is_none()) {
                    assert!(queue.try_push(Box::new(Record(7, &log))).is_ok());
                    *slot = Some(7);
                }
                assert!(queue.close());
            }
            let mut order: Vec<_> = expected.into_iter().flatten().collect();
            assert_eq!(queue.len(), order.len());
            drop(queue);
            assert_eq!(*log.borrow(), order);
            for item in removed {
                order.push(item.0);
                drop(item);
            }
            assert_eq!(*log.borrow(), order);
        }
    }
}

#[test]
fn returned_box_can_drop_after_the_same_cell_is_reused() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    #[repr(align(4096))]
    struct Item<const N: usize>([u8; N]);
    impl<const N: usize> Drop for Item<N> {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }
    fn cycle<const N: usize>() {
        let queue = Arc::new(BoxQueue::new());
        for id in 0..7 {
            assert!(queue.try_push(Box::new(Item([id; N]))).is_ok());
        }
        let new = Box::new(Item([7; N]));
        let identity = std::ptr::from_ref(&*new);
        let peer = queue.clone();
        let race = thread::spawn(move || peer.try_push(new));
        let old = queue.try_pop().unwrap();
        assert_eq!(identity == std::ptr::from_ref(&*old), N == 0);
        if let Err(retry) = race.join().unwrap() {
            assert_eq!(identity, std::ptr::from_ref(&*retry));
            assert!(queue.try_push(retry).is_ok());
        }
        thread::spawn(move || drop(old)).join().unwrap();
        assert_eq!(DROPS.load(Ordering::Relaxed), 1);
        let successor = queue.try_steal().unwrap();
        assert_eq!(std::ptr::from_ref(&*successor), identity);
        assert_eq!(successor.0, [7; N]);
        drop((successor, queue));
        assert_eq!(DROPS.swap(0, Ordering::Relaxed), 8);
    }
    cycle::<0>();
    cycle::<1>();
}

#[test]
fn sealed_fifo_recovers_each_allocation_in_publication_order() {
    for len in 0..=BoxQueue::<u8>::CAPACITY {
        let limit = 1usize << len;
        for pins in 0..limit {
            if cfg!(miri) && ![0, limit - 1, 0x55 & (limit - 1)].contains(&pins) {
                continue;
            }
            let q = BoxQueue::new();
            let mut addresses = Vec::new();
            for i in 0..len {
                // Equal values make identity the only way to detect a reorder.
                let item = Box::new(5u8);
                addresses.push(std::ptr::from_ref(item.as_ref()));
                if pins & (1 << i) == 0 {
                    q.try_push(item).unwrap();
                } else {
                    q.try_push_local(item).unwrap();
                }
            }

            assert!(q.close());
            assert!(!q.close());
            assert!(q.try_steal_oldest().is_none());
            assert!(q.try_steal().is_none());
            for address in addresses {
                let returned = q.try_pop().unwrap();
                assert_eq!(address, std::ptr::from_ref(returned.as_ref()));
            }
            assert!(q.try_pop().is_none());
            let final_item = Box::new(5u8);
            let address = std::ptr::from_ref(final_item.as_ref());
            let rejected = q.try_push(final_item).unwrap_err();
            assert_eq!(address, std::ptr::from_ref(rejected.as_ref()));
        }
    }
}

#[test]
fn recycled_cell_transfers_distinct_credits_for_one_strong_allocation() {
    use verus_memory::Strong;

    for pinned in [false, true] {
        let drops = Arc::new(AtomicUsize::new(0));
        let first = Strong::new(Probe(drops.clone()));
        let address = std::ptr::from_ref(&*first);
        let second = first.clone();
        let q = BoxQueue::new();
        assert!(q.try_push(Box::new(first)).is_ok());
        let prior = q.try_pop().unwrap();
        assert_eq!(prior.strong_count(), 2);
        if pinned {
            assert!(q.try_push_local(Box::new(second)).is_ok());
        } else {
            assert!(q.try_push(Box::new(second)).is_ok());
        }
        let worker = thread::spawn(move || drop(prior));
        let next = if pinned {
            assert!(q.try_steal().is_none());
            q.try_pop().unwrap()
        } else {
            q.try_steal().unwrap()
        };
        // A close may race another publication of the returned credit.
        // Whether accepted or rolled back, the box must be identical.
        let inbox = BoxQueue::new();
        let allocation = std::ptr::from_ref(next.as_ref());
        let survivor = thread::scope(|scope| {
            scope.spawn(|| inbox.close());
            let attempt = if pinned {
                inbox.try_push_local(next)
            } else {
                inbox.try_push(next)
            };
            match attempt {
                Ok(()) => inbox.try_pop().unwrap(),
                Err(returned) => returned,
            }
        });
        assert_eq!(allocation, std::ptr::from_ref(survivor.as_ref()));
        let loan = &**survivor;
        drop(inbox);
        worker.join().unwrap();
        assert_eq!(survivor.strong_count(), 1);
        assert_eq!(address, std::ptr::from_ref(loan));
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        drop(survivor);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn counted_cell_bursts_recover_every_share() {
    use verus_memory::Strong;

    let drops = Arc::new(AtomicUsize::new(0));
    let root = Strong::new(Probe(drops.clone()));
    let loan = &*root;
    for pattern in 0..=u8::MAX {
        let mask = pattern & 127;
        let queue = BoxQueue::new();
        for i in 0..7 {
            let item = Box::new(root.clone());
            let result = if mask & (1 << i) != 0 {
                queue.try_push_local(item)
            } else {
                queue.try_push(item)
            };
            assert!(result.is_ok());
            assert_eq!(root.strong_count(), queue.len() + 1);
        }
        let rejected = queue.try_push(Box::new(root.clone())).unwrap_err();
        assert_eq!(root.strong_count(), 9);
        drop(rejected);
        let movable = 7 - mask.count_ones();
        for i in 0..movable {
            let handle = if i & 1 == 0 {
                queue.try_steal_oldest()
            } else {
                queue.try_steal()
            };
            let handle = handle.unwrap();
            assert!(std::ptr::eq(loan, &**handle));
            assert_eq!(root.strong_count(), queue.len() + 2);
            drop(handle);
            assert_eq!(root.strong_count(), queue.len() + 1);
        }
        assert!(queue.try_steal().is_none());
        assert!(queue.try_steal_oldest().is_none());
        if let Some(item) = queue.try_pop() {
            drop(item);
            assert!(queue.try_push(Box::new(root.clone())).is_ok());
        }
        assert!(queue.close());
        assert!(queue.try_push_local(Box::new(root.clone())).is_err());
        assert_eq!(root.strong_count(), queue.len() + 1);
        assert!(!queue.close());
        assert!(queue.try_steal().is_none());
        assert!(queue.try_steal_oldest().is_none());
        if pattern & 128 != 0 {
            let pending = queue.len();
            for remaining in (0..pending).rev() {
                drop(queue.try_pop().unwrap());
                assert_eq!(root.strong_count(), remaining + 1);
            }
            assert!(queue.try_pop().is_none());
        }
        drop(queue);
        assert_eq!(root.strong_count(), 1);
        assert_eq!(loan.0.load(Ordering::Relaxed), 0);
    }
    drop(root);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn two_publishers_racing_close_return_each_allocation_once() {
    let drops = Arc::new(AtomicUsize::new(0));
    for local in [false, true] {
        let q = BoxQueue::new();
        for id in 0..6 {
            let item = Box::new((id, Probe(drops.clone())));
            assert!(q.try_push_local(item).is_ok());
        }
        let a = Box::new((6, Probe(drops.clone())));
        let b = Box::new((7, Probe(drops.clone())));
        let first = std::ptr::from_ref(a.as_ref());
        let second = std::ptr::from_ref(b.as_ref());
        let start = std::sync::Barrier::new(3);
        let (left, right) = thread::scope(|scope| {
            let left = scope.spawn(|| {
                start.wait();
                q.try_push(a)
            });
            let right = scope.spawn(|| {
                start.wait();
                if local {
                    q.try_push_local(b)
                } else {
                    q.try_push(b)
                }
            });
            start.wait();
            assert!(q.close());
            (left.join().unwrap(), right.join().unwrap())
        });
        assert!(left.is_err() || right.is_err());
        // Closing excludes thieves even when the accepted item is movable.
        assert!(q.try_steal_oldest().is_none());
        for id in 0..6 {
            assert_eq!(q.try_pop().unwrap().0, id);
        }
        let mut winner = q.try_pop();
        let a = left.err().unwrap_or_else(|| winner.take().unwrap());
        let b = right.err().unwrap_or_else(|| winner.take().unwrap());
        assert!(winner.is_none());
        assert!(q.try_pop().is_none());
        assert_eq!(first, std::ptr::from_ref(a.as_ref()));
        assert_eq!(second, std::ptr::from_ref(b.as_ref()));
        drop(q);
        assert_eq!(drops.load(Ordering::Relaxed), 6);
        drop((a, b));
        assert_eq!(drops.swap(0, Ordering::Relaxed), 8);
    }
}

#[test]
fn public_ticket_rejection_preserves_every_input_byte() {
    use verus_memory::IndexQueue;

    for id in 0..=u8::MAX {
        for pinned in [false, true] {
            let queue = IndexQueue::new();
            let push = |item| {
                if pinned {
                    queue.try_push_local(item)
                } else {
                    queue.try_push(item)
                }
            };
            if id >= 128 {
                assert_eq!(push(id), Err(id));
                assert!(queue.is_empty());
            }
            let duplicate = id & 127;
            for count in 1..=IndexQueue::CAPACITY {
                assert_eq!(push(duplicate), Ok(()));
                assert_eq!(queue.len(), count);
                assert_eq!(queue.has_movable(), !pinned);
            }
            assert_eq!(push(id), Err(id));
            assert_eq!(queue.try_pop(), Some(duplicate));
            assert!(queue.close());
            assert_eq!(push(id), Err(id));
            assert!(!queue.has_movable());
            assert_eq!(queue.try_steal(), None);
            assert_eq!(queue.try_steal_oldest(), None);
            for count in (1..IndexQueue::CAPACITY).rev() {
                assert_eq!(queue.len(), count);
                assert_eq!(queue.try_pop(), Some(duplicate));
            }
            assert!(queue.is_empty());
            assert!(queue.is_closed());
        }
    }
}

#[test]
fn rejected_destructor_can_reenter_and_unwind_without_losing_tickets() {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    struct Item(u8, Option<Box<dyn FnOnce() + Send>>);

    impl Drop for Item {
        fn drop(&mut self) {
            if let Some(callback) = self.1.take() {
                callback();
            }
        }
    }

    for sealed in [false, true] {
        let queue = Arc::new(BoxQueue::new());
        for id in 0..7 {
            assert!(queue.try_push_local(Box::new(Item(id, None))).is_ok());
        }
        if sealed {
            assert!(queue.close());
        }
        let reentrant = queue.clone();
        let offered = Box::new(Item(
            7,
            Some(Box::new(move || {
                let first = reentrant.try_pop().unwrap();
                assert_eq!(first.0, 0);
                if sealed {
                    assert_eq!(reentrant.try_push(first).unwrap_err().0, 0);
                } else {
                    assert!(reentrant.try_push(first).is_ok());
                }
                panic!("rejected item");
            })),
        ));
        let address = std::ptr::from_ref(offered.as_ref());
        let rejected = queue.try_push(offered).unwrap_err();
        assert_eq!(address, std::ptr::from_ref(rejected.as_ref()));
        let failure = catch_unwind(AssertUnwindSafe(|| drop(rejected))).unwrap_err();
        assert_eq!(failure.downcast_ref::<&str>(), Some(&"rejected item"));
        assert_eq!(queue.is_closed(), sealed);
        for id in 1..7 {
            assert_eq!(queue.try_pop().unwrap().0, id);
        }
        assert_eq!(queue.try_steal().map(|item| item.0), (!sealed).then_some(0));
        assert!(queue.is_empty());
    }
}

#[test]
fn queue_only_final_owner_survives_every_sparse_layout() {
    use verus_memory::Strong;

    for mask in 1u8..=127 {
        for sealed in [false, true] {
            let drops = Arc::new(AtomicUsize::new(0));
            let root = Strong::new(Probe(drops.clone()));
            let queue = BoxQueue::new();
            for i in 0..7 {
                let handle = Box::new(root.clone());
                let result = if mask & (1 << i) != 0 {
                    queue.try_push_local(handle)
                } else {
                    queue.try_push(handle)
                };
                assert!(result.is_ok());
            }
            while let Some(handle) = queue.try_steal() {
                drop(handle);
            }
            if sealed {
                assert!(queue.close());
            }
            assert_eq!(root.strong_count(), mask.count_ones() as usize + 1);
            drop(root);
            assert_eq!(drops.load(Ordering::Relaxed), 0);
            drop(queue);
            assert_eq!(drops.load(Ordering::Relaxed), 1);
        }
    }
}
