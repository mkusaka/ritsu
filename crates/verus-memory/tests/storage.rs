use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use verus_memory::{Arena, ConcurrentSlab, Ring, StealDeque};

#[test]
fn wrapped_storage_and_stolen_jobs_match_reference() {
    for capacity in 0..=8 {
        let mut ring = Ring::with_capacity(capacity);
        let mut deque = StealDeque::with_capacity(capacity);
        let mut model = VecDeque::new();
        for i in 0..200 {
            if capacity == 0 {
                assert_eq!(ring.try_push(i), Err(i));
            } else {
                assert_eq!(ring.try_push(i), Ok(()));
                assert_eq!(ring.pop(), Some(i));
            }
            deque.push_back(i);
            model.push_back(i);
            if i % 3 == 1 {
                let selected = model
                    .iter()
                    .rposition(|v| v % 4 == 0)
                    .and_then(|pos| model.remove(pos));
                assert_eq!(deque.steal_matching(|v| v % 4 == 0), selected);
            }
            if i % 2 == 0 {
                assert_eq!(deque.pop_front(), model.pop_front());
            }
        }
        while let Some(value) = model.pop_front() {
            assert_eq!(deque.pop_front(), Some(value));
        }
        assert!(deque.is_empty());
    }
}

#[test]
fn stale_and_foreign_keys_never_alias() {
    let mut a = Arena::new();
    let mut b = Arena::new();
    let old = a.insert(String::from("first"));
    let foreign = b.insert(23);
    assert!(a.get(foreign).is_none());
    assert_eq!(a.remove(old).unwrap(), "first");
    let key = a.insert(String::from("second"));
    assert!(a.get_mut(old).is_none());
    assert!(a.remove(old).is_none());
    assert_eq!(a.get(key).unwrap(), "second");
}

struct Probe(Arc<AtomicUsize>);
impl Drop for Probe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn concurrent_retirement_waits_for_every_observer() {
    let drops = Arc::new(AtomicUsize::new(0));
    let slab = ConcurrentSlab::new();
    let key = slab.insert(Probe(drops.clone()));
    let lease = slab.acquire(key).unwrap();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let extra = lease.clone();
            let slab = &slab;
            scope.spawn(move || {
                let _extra_after_close = extra.clone();
                slab.retire(key)
            });
        }
    });
    assert!(!slab.retire(key));
    assert!(slab.acquire(key).is_none());
    assert_eq!(drops.load(Ordering::Relaxed), 0);
    assert_eq!(slab.occupied(), 1);
    drop(lease);
    assert_eq!(slab.occupied(), 0);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    let current = slab.insert(Probe(drops.clone()));
    assert_ne!(key, current);
    assert!(slab.retire(current));
    assert_eq!(drops.load(Ordering::Relaxed), 2);
}

#[test]
fn admission_matches_oldest_local_and_newest_movable_across_recycling() {
    use verus_memory::AdmissionDeque;
    let mut pool = AdmissionDeque::default();
    let mut reference = VecDeque::new();
    let mut seed = 2027u32;
    for id in 0..if cfg!(miri) { 256 } else { 100_000 } {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        match seed >> 29 {
            0..=3 if reference.len() < 64 => {
                let movable = seed & 32 != 0;
                pool.push_back(id, movable);
                reference.push_back((id, movable));
            }
            4..=5 => {
                let expected = reference
                    .iter()
                    .rposition(|&(_, m)| m)
                    .and_then(|i| reference.remove(i));
                assert_eq!(pool.steal(), expected.map(|(v, _)| v));
            }
            _ => assert_eq!(pool.pop_front(), reference.pop_front().map(|(v, _)| v)),
        }
        assert_eq!(pool.len(), reference.len());
        assert_eq!(pool.is_empty(), reference.is_empty());
    }
    while let Some((expected, _)) = reference.pop_front() {
        assert_eq!(pool.pop_front(), Some(expected));
    }
    assert!(pool.steal().is_none());
}

#[test]
fn independent_groups_and_scoped_panic_release_once() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let drops = Arc::new(AtomicUsize::new(0));
    let slab = ConcurrentSlab::new();
    let key = slab.insert(Probe(drops.clone()));
    let a = slab.acquire(key).unwrap();
    let b = slab.acquire(key).unwrap();
    let clone = a.clone();
    let result = catch_unwind(AssertUnwindSafe(|| {
        slab.with(key, |_| {
            assert!(slab.retire(key));
            assert!(slab.acquire(key).is_none());
            panic!("release a scoped claim");
        })
    }));
    assert!(result.is_err());
    drop(a);
    drop(b);
    assert_eq!(slab.occupied(), 1);
    drop(clone);
    assert_eq!(slab.occupied(), 0);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn strong_release_drops_once_after_last_remote_read() {
    use verus_memory::Strong;
    let drops = Arc::new(AtomicUsize::new(0));
    let value = Strong::new(Probe(drops.clone()));
    let retained = value.clone();
    let addr = std::ptr::from_ref(&*value);
    drop(value);
    assert_eq!(addr, std::ptr::from_ref(&*retained));
    let other = retained.clone();
    std::thread::spawn(move || {
        assert_eq!(other.0.load(Ordering::Relaxed), 0);
        drop(other);
    })
    .join()
    .unwrap();
    assert_eq!(drops.load(Ordering::Relaxed), 0);
    std::thread::spawn(move || drop(retained)).join().unwrap();
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn strong_box_handles_borrowed_and_overaligned_values() {
    use verus_memory::Strong;
    #[repr(align(128))]
    struct Aligned<'a>(&'a str);
    let name = String::from("allocation");
    let value = Strong::new(Aligned(&name));
    assert_eq!(value.clone().0, "allocation");
    assert_eq!(std::ptr::from_ref(&*value).align_offset(128), 0);
    drop(Strong::new(()).clone());
}

#[test]
fn full_wrapped_fifo_preserves_every_payload() {
    for capacity in [0, 1, 2, 3, 7, 8, 31] {
        let mut ring = Ring::with_capacity(capacity);
        let mut model = VecDeque::new();
        let mut next = 0;
        for turn in 0..if cfg!(miri) { 4 } else { 128 } {
            while model.len() < capacity {
                ring.try_push(Box::new(next)).unwrap();
                model.push_back(next);
                next += 1;
            }
            let rejected = Box::new(next);
            let ptr = std::ptr::from_ref(rejected.as_ref());
            let returned = ring.try_push(rejected).unwrap_err();
            assert_eq!(ptr, std::ptr::from_ref(returned.as_ref()));
            for _ in 0..=turn % capacity.max(1) {
                assert_eq!(ring.pop().map(|v| *v), model.pop_front());
            }
            assert_eq!(ring.len(), model.len());
        }
        while let Some(v) = model.pop_front() {
            assert_eq!(ring.pop(), Some(Box::new(v)));
        }
        assert!(ring.is_empty());
    }
}

#[test]
fn stealing_across_wrap_preserves_the_unselected_sequence() {
    for capacity in 1..=if cfg!(miri) { 3 } else { 11 } {
        for shift in 0..capacity {
            for selected in 0..capacity {
                let mut q = StealDeque::with_capacity(capacity);
                for i in 0..capacity {
                    q.push_back(i);
                }
                for i in 0..shift {
                    let item = q.pop_front().unwrap();
                    assert_eq!(item, i);
                    q.push_back(capacity + i);
                }
                let target = shift + selected;
                assert_eq!(q.steal_matching(|i| *i <= target), Some(target));
                for expected in (shift..shift + capacity).filter(|i| *i != target) {
                    assert_eq!(q.pop_front(), Some(expected));
                }
                assert!(q.is_empty());
            }
        }
    }
}

#[test]
fn arena_values_skip_holes_and_follow_reused_slots() {
    let mut arena = Arena::new();
    assert_eq!(arena.values().count(), 0);
    let first = arena.insert(1);
    let second = arena.insert(2);
    let _third = arena.insert(3);
    assert_eq!(arena.remove(second), Some(2));
    assert!(arena.values().copied().eq([1, 3]));
    assert_eq!(arena.remove(first), Some(1));
    let _fourth = arena.insert(4);
    assert!(arena.values().copied().eq([4, 3]));
}

#[test]
fn grow_wrapped_full_deque_transfers_each_box_once() {
    for cap in 0..=if cfg!(miri) { 3 } else { 12 } {
        for head in 0..cap.max(1) {
            let mut q = StealDeque::with_capacity(cap);
            let mut addresses = VecDeque::new();
            for i in 0..cap + head + 1 {
                if i >= cap && i < cap + head {
                    let removed: Box<usize> = q.pop_front().unwrap();
                    assert_eq!(
                        addresses.pop_front(),
                        Some(std::ptr::from_ref(removed.as_ref()))
                    );
                }
                let job = Box::new(i);
                addresses.push_back(std::ptr::from_ref(job.as_ref()));
                q.push_back(job);
            }
            for i in head..=head + cap {
                let item = q.pop_front().unwrap();
                assert_eq!(*item, i);
                assert_eq!(
                    addresses.pop_front(),
                    Some(std::ptr::from_ref(item.as_ref()))
                );
            }
            assert!(addresses.is_empty() && q.is_empty());
        }
    }
}

#[test]
fn scoped_last_release_after_nested_retirement_and_unwind() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let drops = Arc::new(AtomicUsize::new(0));
    let slab = ConcurrentSlab::new();
    let key = slab.insert(Probe(drops.clone()));
    let failed = catch_unwind(AssertUnwindSafe(|| {
        slab.with(key, |outer| {
            slab.with(key, |inner| {
                assert!(std::ptr::eq(outer, inner));
                assert!(slab.retire(key));
                assert_eq!(slab.occupied(), 1);
            })
            .unwrap();
            assert_eq!(drops.load(Ordering::SeqCst), 0);
            assert_eq!(slab.occupied(), 1);
            panic!("release the final scoped group");
        });
    }));
    assert!(failed.is_err());
    assert_eq!(slab.occupied(), 0);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn strong_borrow_keeps_allocation_live_after_remote_releases() {
    use verus_memory::Strong;
    let drops = Arc::new(AtomicUsize::new(0));
    let owner = Strong::new(Probe(drops.clone()));
    let rights = [owner.clone(), owner.clone()];
    let loan = &*owner;
    std::thread::scope(|scope| {
        for right in rights {
            scope.spawn(move || drop(right));
        }
    });
    assert_eq!(loan.0.load(Ordering::Relaxed), 0);
    assert_eq!(owner.strong_count(), 1);
    drop(owner);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn wrapped_steal_keeps_stateful_predicate_order_and_unwind_safety() {
    let mut queue = StealDeque::with_capacity(4);
    for x in 0..4 {
        queue.push_back(x);
    }
    assert_eq!(queue.pop_front(), Some(0));
    queue.push_back(4);
    let mut seen = Vec::new();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        queue.steal_matching(|&value| {
            seen.push(value);
            assert_ne!(value, 2);
            false
        })
    }));
    assert!(panic.is_err());
    assert_eq!(seen, [4, 3, 2]);
    assert_eq!(queue.len(), 4);
    seen.clear();
    let found = queue.steal_matching(|&value| {
        seen.push(value);
        seen.len() == 3
    });
    assert_eq!(seen, [4, 3, 2]);
    assert_eq!(found, Some(2));
    assert_eq!(queue.pop_front(), Some(1));
    assert_eq!(queue.pop_front(), Some(3));
    assert_eq!(queue.pop_front(), Some(4));
    assert!(queue.is_empty());
}

#[test]
fn strong_successor_loan_survives_every_predecessor() {
    use verus_memory::Strong;
    let drops = Arc::new(AtomicUsize::new(0));
    let mut current = Strong::new(Probe(drops.clone()));
    let original = std::ptr::from_ref(&*current);
    for _ in 0..8 {
        let successor = current.clone();
        let loan = &*successor;
        std::thread::spawn(move || drop(current)).join().unwrap();
        assert_eq!(std::ptr::from_ref(loan), original);
        assert_eq!(loan.0.load(Ordering::Relaxed), 0);
        assert_eq!(successor.strong_count(), 1);
        current = successor;
    }
    drop(current);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn unwinding_final_owner_releases_its_nested_credit() {
    use verus_memory::Strong;

    #[repr(align(128))]
    struct Outer {
        nested: Strong<Probe>,
        observed: Arc<AtomicUsize>,
    }

    impl Drop for Outer {
        fn drop(&mut self) {
            self.observed
                .store(self.nested.strong_count(), Ordering::Relaxed);
            panic!("outer owner");
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(AtomicUsize::new(0));
    let inner = Strong::new(Probe(drops.clone()));
    let loan = &*inner;
    let original = Strong::new(Outer {
        nested: inner.clone(),
        observed: observed.clone(),
    });
    let last = original.clone();
    assert!(std::ptr::eq(&*last, &*original));
    drop(original);
    assert_eq!(observed.load(Ordering::Relaxed), 0);

    let failure = std::thread::spawn(move || drop(last)).join().unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"outer owner"));
    assert_eq!(observed.load(Ordering::Relaxed), 2);
    assert_eq!(inner.strong_count(), 1);
    assert_eq!(loan.0.load(Ordering::Relaxed), 0);
    drop(inner);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn final_slab_destructor_can_reenter_then_unwind_without_poisoning() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::rc::Rc;

    struct Reenter(Option<Rc<ConcurrentSlab<Reenter>>>);

    impl Drop for Reenter {
        fn drop(&mut self) {
            if let Some(table) = self.0.take() {
                assert_eq!(table.occupied(), 0);
                let inner = table.insert(Reenter(None));
                assert!(table.retire(inner));
                panic!("after reentry");
            }
        }
    }

    for leased in [false, true] {
        let table = Rc::new(ConcurrentSlab::new());
        let key = table.insert(Reenter(Some(table.clone())));
        let error = catch_unwind(AssertUnwindSafe(|| {
            let lease = leased.then(|| table.acquire(key).unwrap());
            assert!(table.retire(key));
            assert!(table.acquire(key).is_none());
            drop(lease);
        }))
        .unwrap_err();
        assert_eq!(error.downcast_ref::<&str>(), Some(&"after reentry"));
        assert_eq!(table.occupied(), 0);
        let current = table.insert(Reenter(None));
        assert!(!table.retire(key));
        assert!(table.retire(current));
    }
}

#[test]
fn wrapped_steal_distinguishes_equal_payloads_by_probe_order() {
    for width in 1..=7 {
        for shift in 0..width {
            for stop in 0..=width {
                let mut queue = StealDeque::with_capacity(width);
                let mut expected = VecDeque::new();
                for i in 0..width + shift {
                    if i >= width {
                        drop(queue.pop_front().unwrap());
                        expected.pop_front();
                    }
                    let value = Box::new(42u8);
                    expected.push_back(std::ptr::from_ref(&*value));
                    queue.push_back(value);
                }
                let mut probes = 0;
                let result = queue.steal_matching(|item| {
                    let address = std::ptr::from_ref(&**item);
                    assert_eq!(address, expected[width - 1 - probes]);
                    probes += 1;
                    probes == stop + 1
                });
                assert_eq!(probes, width.min(stop + 1));
                if stop < width {
                    let chosen = result.unwrap();
                    assert_eq!(
                        std::ptr::from_ref(&*chosen),
                        expected.remove(width - 1 - stop).unwrap()
                    );
                } else {
                    assert!(result.is_none());
                }
                for address in expected {
                    let survivor = queue.pop_front().unwrap();
                    assert_eq!(std::ptr::from_ref(&*survivor), address);
                }
                assert!(queue.is_empty());
            }
        }
    }
}

#[test]
fn concurrent_retain_and_release_keep_borrowed_value_until_final_drop() {
    use std::sync::Barrier;
    use verus_memory::Strong;

    struct Record<'a> {
        writes: [AtomicUsize; 2],
        drops: &'a AtomicUsize,
    }

    impl Drop for Record<'_> {
        fn drop(&mut self) {
            assert_eq!(self.writes[0].load(Ordering::Relaxed), 1);
            assert_eq!(self.writes[1].load(Ordering::Relaxed), 1);
            assert_eq!(self.drops.fetch_add(1, Ordering::Relaxed), 0);
        }
    }

    let drops = AtomicUsize::new(0);
    let start = Barrier::new(2);
    let owner = Strong::new(Record {
        writes: [AtomicUsize::new(0), AtomicUsize::new(0)],
        drops: &drops,
    });
    let peer = owner.clone();
    std::thread::scope(|scope| {
        for (id, handle) in [owner, peer].into_iter().enumerate() {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                let loan = &*handle;
                for _ in 0..if cfg!(miri) { 4 } else { 256 } {
                    let temporary = handle.clone();
                    assert!(std::ptr::eq(loan, &*temporary));
                    drop(temporary);
                }
                loan.writes[id].store(1, Ordering::Relaxed);
                drop(handle);
            });
        }
    });
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

mod handoff {
    use std::{sync, thread};
    use verus_memory::{Strong, StrongWithWeak};

    include!("support/strong_handoff.rs");

    #[test]
    fn live_observer_hands_off_the_same_allocation_twice() {
        live_successors();
    }

    #[test]
    fn acquired_peer_and_final_debit_publish_both_writes() {
        transfer();
    }

    #[test]
    fn last_group_releases_the_arena_before_its_retired_node() {
        drain_last_group(true);
    }

    #[test]
    fn independent_slab_claims_publish_before_final_removal() {
        independent_claim_handoff();
    }

    #[test]
    fn last_group_releases_an_orphaned_table_before_its_live_node() {
        drain_last_group(false);
    }
}

#[test]
fn arena_mutation_preserves_every_other_key_across_sparse_reuse() {
    for mask in 0u8..64 {
        let mut arena = Arena::new();
        let mut foreign = Arena::new();
        let mut keys: [_; 6] = std::array::from_fn(|i| arena.insert(i));
        let old = keys;
        let mut model = [0, 1, 2, 3, 4, 5];
        let mut gaps = Vec::new();
        for (i, key) in old.into_iter().enumerate() {
            let other = foreign.insert(i);
            assert!(arena.get_mut(other).is_none());
            assert!(arena.remove(other).is_none());
            if mask & (1 << i) != 0 {
                assert_eq!(arena.remove(key), Some(i));
                gaps.push(i);
            }
        }
        assert_eq!(arena.len(), keys.len() - gaps.len());
        assert_eq!(arena.is_empty(), mask == 63);
        while let Some(i) = gaps.pop() {
            model[i] += 10;
            keys[i] = arena.insert(model[i]);
            assert_ne!(keys[i], old[i]);
            assert!(arena.get_mut(old[i]).is_none());
            assert!(arena.remove(old[i]).is_none());
        }
        for (i, key) in keys.into_iter().enumerate() {
            *arena.get_mut(key).unwrap() += 100;
            model[i] += 100;
            for (index, current) in keys.into_iter().enumerate() {
                assert_eq!(arena.get(current), Some(&model[index]));
            }
            assert!(arena.values().copied().eq(model));
            assert_eq!(arena.len(), keys.len());
        }
    }
}

#[test]
fn slab_retired_generations_cannot_touch_a_successor() {
    let slab = ConcurrentSlab::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let sentinel = slab.insert((usize::MAX, Probe(drops.clone())));
    let neighbor = slab.acquire(sentinel).unwrap();
    let mut stale = Vec::new();
    for generation in 0..if cfg!(miri) { 8 } else { 32 } {
        let key = slab.insert((generation, Probe(drops.clone())));
        assert_eq!(slab.occupied(), 2);
        for &old in &stale {
            assert_ne!(old, key);
            assert!(!slab.retire(old));
            assert!(slab.acquire(old).is_none());
            assert!(slab.with(old, |_| ()).is_none());
        }
        let lease = slab.acquire(key).unwrap();
        let sibling = lease.clone();
        let other = slab.acquire(key).unwrap();
        assert!(std::ptr::eq(&*lease, &*other));
        if generation & 1 == 0 {
            assert!(slab.retire(key));
            assert!(slab.acquire(key).is_none());
            assert!(slab.with(key, |_| ()).is_none());
            drop(lease);
            let release = std::thread::spawn(move || drop(sibling));
            release.join().unwrap();
            assert_eq!(slab.occupied(), 2);
            assert_eq!((*other).0, generation);
            drop(other);
        } else {
            drop((sibling, lease, other));
            assert_eq!(slab.with(key, |node| node.0), Some(generation));
            assert!(slab.retire(key));
        }
        assert_eq!(slab.occupied(), 1);
        assert_eq!(drops.load(Ordering::Relaxed), generation + 1);
        assert_eq!(slab.with(sentinel, |node| node.0), Some(usize::MAX));
        let current = slab.acquire(sentinel).unwrap();
        assert!(std::ptr::eq(&*current, &*neighbor));
        stale.push(key);
    }
    assert!(slab.retire(sentinel));
    assert_eq!(drops.load(Ordering::Relaxed), stale.len());
    drop(neighbor);
    assert_eq!(drops.load(Ordering::Relaxed), stale.len() + 1);
}

#[test]
fn orphaned_table_unwind_still_releases_the_last_claim_node() {
    struct Item(Arc<AtomicUsize>, bool);

    impl Drop for Item {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
            assert!(!self.1, "unrelated resident panicked");
        }
    }

    for retired in [false, true] {
        let table = ConcurrentSlab::new();
        let dropped = Arc::new(AtomicUsize::new(0));
        table.insert(Item(dropped.clone(), true));
        let key = table.insert(Item(dropped.clone(), false));
        let lease = table.acquire(key).unwrap();
        if retired {
            assert!(table.retire(key));
        }
        drop(table);
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(lease)));
        assert!(outcome.is_err());
        assert_eq!(dropped.load(Ordering::Relaxed), 2);
    }
}
