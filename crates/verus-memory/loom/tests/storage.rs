use loom::{sync, thread};
use sync::Arc;
mod storage {
    include!("../../src/storage.rs");
}
use storage::{Arena, Key};
mod strong {
    include!("../../src/strong.rs");

    #[test]
    fn paused_retain_retries_only_a_changed_count() {
        use super::{thread, Arc};

        struct Probe(Arc<AtomicUsize>);
        impl Drop for Probe {
            fn drop(&mut self) {
                assert_eq!(self.0.fetch_add(1, Ordering::Relaxed), 0);
            }
        }

        for restore in [false, true] {
            loom::model(move || {
                let drops = Arc::new(AtomicUsize::new(0));
                let root = Strong::new(Probe(drops.clone()));
                let peer = root.clone();
                let loan = &*root;
                let count = &root.allocation().owners;
                let mut previous = count.load(OBSERVE);
                assert_eq!(previous, 2);

                // Pause after the load. Force either 2 -> 1 or 2 -> 1 -> 2.
                thread::spawn(move || drop(peer)).join().unwrap();
                let replacement = restore.then(|| root.clone());
                let mut retries = 0;
                let fresh = loop {
                    clone_attempt!(
                        count, previous, [], reply => reply,
                        panic!("unexpected count exhaustion"),
                        {
                            retries += 1;
                            assert_eq!(retries, 1);
                            assert_eq!(previous, 1);
                        },
                        break cloned_owner!(Strong, root, PhantomData),
                    );
                };
                assert_eq!(retries, usize::from(!restore));
                assert!(std::ptr::eq(loan, &*fresh));
                drop(replacement);
                drop(root);
                assert_eq!(fresh.strong_count(), 1);
                assert_eq!(drops.load(Ordering::Relaxed), 0);
                drop(fresh);
                assert_eq!(drops.load(Ordering::Relaxed), 1);
            });
        }
    }
}
use strong::Strong;
mod weak {
    include!("../../src/weak.rs");

    // The early return drops the provisional anchor while the lock
    // remains held. Native tests also exercise panic and poison here.
    fn interrupted(
        weak: &Weak<i32>,
        slot: &Option<Strong<i32>>,
        retain: impl FnOnce(&Strong<i32>) -> Option<Strong<i32>>,
    ) -> Option<(Anchor<i32>, Strong<i32>)> {
        upgrade_pair!(slot, payload, weak.anchor.clone(), retain(payload)?)
    }

    #[test]
    fn failed_upgrade_returns_anchor_before_final_release() {
        loom::model(|| {
            let owner = StrongWithWeak::new(7);
            let weak = owner.downgrade();
            let slot = weak.anchor.lock().unwrap();
            let release = super::thread::spawn(move || drop(owner));
            let result = interrupted(&weak, &slot, |payload| {
                assert_eq!(weak.anchor.strong_count(), 3);
                assert_eq!(payload.strong_count(), 2);
                None
            });
            assert!(result.is_none());
            assert_eq!(weak.anchor.strong_count(), 2);
            drop(slot);
            release.join().unwrap();
            assert!(weak.upgrade().is_none());
            assert_eq!(weak.anchor.strong_count(), 1);
        });
    }
}
mod slab {
    include!("../../src/slab.rs");
}
use slab::{ConcurrentSlab, Lease};
mod shard {
    include!("../../src/shard.rs");
}

#[test]
fn retain_racing_retirement() {
    loom::model(|| {
        let slab = Arc::new(ConcurrentSlab::new());
        let key = slab.insert(Arc::new(7));
        assert_eq!(slab.with(key, |v| **v), Some(7));
        let owner = slab.clone();
        let observing = thread::spawn(move || {
            if let Some(lease) = owner.acquire(key) {
                let copy = lease.clone();
                drop(lease);
                assert_eq!(**copy, 7);
            }
        });
        assert!(slab.retire(key));
        observing.join().unwrap();
        assert_eq!(slab.occupied(), 0);
        assert!(slab.acquire(key).is_none());
        let next = slab.insert(Arc::new(8));
        assert_ne!(next, key);
        assert!(slab.retire(next));
    });
}

#[test]
fn arena_reuse() {
    let mut arena = Arena::new();
    assert!(arena.is_empty());
    let key = arena.insert(9);
    assert_eq!(arena.remove(key), Some(9));
    assert_eq!(storage::physical(1, 1, 2), 0);
}

#[test]
fn final_owner_observes_released_writes() {
    use sync::atomic::{AtomicUsize, Ordering};
    struct Probe {
        published: AtomicUsize,
        returned: AtomicUsize,
        destroyed: Arc<AtomicUsize>,
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            // The final RMW must acquire an earlier owner's release.
            assert_eq!(self.published.load(Ordering::Relaxed), 19);
            assert_eq!(self.returned.load(Ordering::Relaxed), 23);
            assert_eq!(self.destroyed.fetch_add(1, Ordering::Relaxed), 0);
        }
    }
    loom::model(|| {
        let destroyed = Arc::new(AtomicUsize::new(0));
        let value = Strong::new(Probe {
            published: AtomicUsize::new(0),
            returned: AtomicUsize::new(0),
            destroyed: destroyed.clone(),
        });
        let peer = value.clone();
        let writer = thread::spawn(move || {
            peer.published.store(19, Ordering::Relaxed);
            drop(peer);
        });
        let copy = value.clone();
        let outstanding = &*copy;
        drop(value);
        // A separate owner can already have released its credit.
        // This loan still prevents physical reclamation.
        assert_eq!(outstanding.destroyed.load(Ordering::Relaxed), 0);
        outstanding.returned.store(23, Ordering::Relaxed);
        drop(copy);
        writer.join().unwrap();
        assert_eq!(destroyed.load(Ordering::Relaxed), 1);
    });
}

// Use no raw storage in this control. Weakening a real allocator would
// invalidate its safety contract before stale visibility could be tested.
#[test]
#[should_panic(expected = "missing last-owner acquire")]
fn relaxed_last_owner_can_miss_a_write() {
    use sync::atomic::{AtomicUsize, Ordering};
    loom::model(|| {
        let state = Arc::new((AtomicUsize::new(2), AtomicUsize::new(0)));
        let writer = state.clone();
        let thread = thread::spawn(move || {
            writer.1.store(19, Ordering::Relaxed);
            writer.0.fetch_sub(1, Ordering::AcqRel);
        });
        if state.0.fetch_sub(1, Ordering::Relaxed) == 1 {
            assert_eq!(
                state.1.load(Ordering::Relaxed),
                19,
                "missing last-owner acquire"
            );
        }
        thread.join().unwrap();
    });
}

#[test]
fn retirement_waits_for_last_member_of_the_last_group() {
    loom::model(|| {
        let slab = ConcurrentSlab::new();
        let key = slab.insert(17);
        let first = slab.acquire(key).unwrap();
        let second = slab.acquire(key).unwrap();
        let survivor = second.clone();
        let remote = thread::spawn(move || drop((first, second)));
        assert!(slab.retire(key));
        assert!(slab.acquire(key).is_none());
        assert_eq!(*survivor, 17);
        assert_eq!(slab.occupied(), 1);
        drop(survivor);
        remote.join().unwrap();
        assert_eq!(slab.occupied(), 0);
        let next = slab.insert(21);
        assert_ne!(next, key);
        assert!(slab.acquire(key).is_none());
        assert_eq!(*slab.acquire(next).unwrap(), 21);
    });
}

#[test]
fn weak_upgrade_and_last_release_never_resurrect() {
    use sync::atomic::{AtomicUsize, Ordering};
    struct Payload(Arc<AtomicUsize>);
    impl Drop for Payload {
        fn drop(&mut self) {
            assert_eq!(self.0.fetch_add(1, Ordering::Relaxed), 0);
        }
    }
    loom::model(|| {
        let dropped = Arc::new(AtomicUsize::new(0));
        let owner = weak::StrongWithWeak::new(Payload(dropped.clone()));
        let weak = owner.downgrade();
        let other = weak.clone();
        let reader = thread::spawn(move || {
            if let Some(owner) = other.upgrade() {
                let copy = owner.clone();
                drop(owner);
                assert_eq!(copy.0.load(Ordering::Relaxed), 0);
            } else {
                assert!(other.upgrade().is_none());
            }
        });
        drop(owner);
        reader.join().unwrap();
        assert!(weak.upgrade().is_none());
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
    });
}

#[test]
fn racing_active_drops_leave_no_stranded_anchor() {
    loom::model(|| {
        let owner = weak::StrongWithWeak::new(7usize);
        let handle = owner.downgrade();
        let copy = owner.clone();
        let remote = thread::spawn(move || drop(copy));
        drop(owner);
        remote.join().unwrap();
        assert!(handle.upgrade().is_none());
    });
}

#[test]
fn scoped_borrow_covers_retire_and_last_group() {
    loom::model(|| {
        let slab = Arc::new(ConcurrentSlab::new());
        let key = slab.insert(42);
        let peer = slab.clone();
        let read = loom::thread::spawn(move || {
            peer.with(key, |value| {
                loom::thread::yield_now();
                assert_eq!(peer.occupied(), 1);
                *value
            })
        });
        assert!(slab.retire(key));
        if let Some(value) = read.join().unwrap() {
            assert_eq!(value, 42);
        }
        assert_eq!(slab.occupied(), 0);
        let next = slab.insert(11);
        assert_ne!(key, next);
        assert!(slab.with(key, |_| ()).is_none());
    });
}

#[test]
fn retired_shard_is_independent_of_foreign_leases() {
    loom::model(|| {
        let pool = Arc::new(shard::ShardedSlab::new(
            std::num::NonZeroUsize::new(2).unwrap(),
        ));
        let a = pool.insert(0, 1);
        let b = pool.insert(1, 2);
        let reader = pool.acquire(a).unwrap();
        let peer = pool.clone();
        let worker = thread::spawn(move || {
            assert_eq!(peer.with(b, |v| *v), Some(2));
            assert!(peer.retire(b));
            if let Some(other) = peer.acquire(a) {
                assert_eq!(*other, 1);
            }
            assert_eq!(*reader, 1);
            drop(reader);
        });
        assert!(pool.retire(a));
        worker.join().unwrap();
        assert_eq!(pool.occupied(), 0);
    });
}

#[test]
fn racing_weak_owners_publish_before_detach() {
    use sync::atomic::{AtomicUsize, Ordering};
    struct Payload {
        left: AtomicUsize,
        right: AtomicUsize,
        destroyed: Arc<AtomicUsize>,
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            assert_eq!(self.left.load(Ordering::Relaxed), 1);
            assert_eq!(self.right.load(Ordering::Relaxed), 2);
            assert_eq!(self.destroyed.fetch_add(1, Ordering::Relaxed), 0);
        }
    }
    loom::model(|| {
        let destroyed = Arc::new(AtomicUsize::new(0));
        let owner = weak::StrongWithWeak::new(Payload {
            left: AtomicUsize::new(0),
            right: AtomicUsize::new(0),
            destroyed: destroyed.clone(),
        });
        let handle = owner.downgrade();
        let peer = handle.upgrade().unwrap();
        let worker = thread::spawn(move || {
            peer.left.store(1, Ordering::Relaxed);
            drop(peer);
        });
        owner.right.store(2, Ordering::Relaxed);
        drop(owner);
        worker.join().unwrap();
        assert!(handle.upgrade().is_none());
        assert_eq!(destroyed.load(Ordering::Relaxed), 1);
    });
}

#[test]
fn failed_second_retain_releases_the_anchor() {
    // Loom unwraps std poisoning internally. The locked injection
    // is exercised by the native test and Miri instead.
    loom::model(|| weak::check_partial_clone(false));
}

#[test]
fn upgrade_overtakes_a_pending_final_release() {
    loom::model(weak::check_takeover);
}

// Pause the producer between placement and publication to force the
// rejected branch while retaining the real Strong and Weak code.
#[cfg(target_has_atomic = "64")]
#[allow(dead_code)] // This fixture uses only the producer rollback path.
mod cancelled {
    include!("../../src/box_queue.rs");

    #[test]
    fn observer_races_final_release_after_physical_rollback() {
        race_rollback(true);
    }

    #[test]
    fn upgraded_owner_can_release_concurrently_with_rollback() {
        race_rollback(false);
    }

    fn race_rollback(keep: bool) {
        use super::{sync, thread, weak, Arc};
        use sync::atomic::AtomicUsize;

        struct Payload {
            callback: sync::Mutex<Option<weak::Weak<Payload>>>,
            drops: Arc<AtomicUsize>,
        }
        impl Drop for Payload {
            fn drop(&mut self) {
                let observer = self.callback.lock().unwrap().take().unwrap();
                assert!(observer.upgrade().is_none());
                assert_eq!(self.drops.fetch_add(1, Ordering::Relaxed), 0);
            }
        }

        loom::model(move || {
            let drops = Arc::new(AtomicUsize::new(0));
            let owner = weak::StrongWithWeak::new(Payload {
                callback: sync::Mutex::new(None),
                drops: drops.clone(),
            });
            let observer = owner.downgrade();
            *owner.callback.lock().unwrap() = Some(observer.clone());

            let q = BoxQueue::new();
            let index = q.0.reserve().unwrap();
            q.0.cells[index].store(Box::new(owner));
            assert!(q.close());
            // Cancel one upgrade while the only external owner is
            // still staged. The slot must keep both fields alive.
            drop(observer.upgrade().unwrap());
            assert_eq!(drops.load(Ordering::Relaxed), 0);
            let remote = observer.clone();
            let task = thread::spawn(move || {
                let peer = remote.upgrade();
                if let Some(owner) = &peer {
                    assert_eq!(owner.drops.load(Ordering::Relaxed), 0);
                }
                if keep {
                    peer
                } else {
                    drop(peer);
                    None
                }
            });
            assert!(q.0.fifo.try_push(index as u8).is_err());
            let rejected = q.0.release(index);
            drop(q);
            drop(rejected);
            let retained = task.join().unwrap();
            let expected = usize::from(retained.is_none());
            assert_eq!(drops.load(Ordering::Relaxed), expected);
            drop(retained);
            assert!(observer.upgrade().is_none());
            let last = observer.clone();
            drop(observer);
            assert!(last.upgrade().is_none());
            assert_eq!(drops.load(Ordering::Relaxed), 1);
        });
    }
}

#[test]
fn final_slab_release_can_reenter_after_removal() {
    use sync::atomic::{AtomicUsize, Ordering};

    struct OnDrop(Option<Box<dyn FnOnce() + Send + Sync>>);

    impl Drop for OnDrop {
        fn drop(&mut self) {
            if let Some(run) = self.0.take() {
                run();
            }
        }
    }

    loom::model(|| {
        let table = Arc::new(ConcurrentSlab::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let inner = table.clone();
        let count = calls.clone();
        let key = table.insert(OnDrop(Some(Box::new(move || {
            assert_eq!(inner.occupied(), 0);
            let nested = inner.insert(OnDrop(None));
            assert!(inner.retire(nested));
            assert_eq!(count.fetch_add(1, Ordering::Relaxed), 0);
        }))));
        let lease = table.acquire(key).unwrap();
        let other = thread::spawn(move || drop(lease));
        assert!(table.retire(key));
        other.join().unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(table.acquire(key).is_none());
        assert_eq!(table.occupied(), 0);
    });
}

mod handoff {
    use super::{sync, thread, weak::StrongWithWeak, Strong};

    include!("../../tests/support/strong_handoff.rs");

    #[test]
    fn live_observer_hands_off_the_same_allocation_twice() {
        loom::model(live_successors);
    }

    #[test]
    fn acquired_peer_and_final_debit_publish_both_writes() {
        loom::model(transfer);
    }

    #[test]
    fn last_group_releases_the_arena_before_its_retired_node() {
        loom::model(|| drain_last_group(true));
    }

    #[test]
    fn independent_slab_claims_publish_before_final_removal() {
        loom::model(independent_claim_handoff);
    }

    #[test]
    fn last_group_releases_an_orphaned_table_before_its_live_node() {
        loom::model(|| drain_last_group(false));
    }
}

#[test]
fn copied_observer_survives_a_racing_closed_anchor_debit() {
    loom::model(|| {
        let owner = weak::StrongWithWeak::new(1);
        let observer = owner.downgrade();
        drop(owner);
        let other = observer.clone();
        let release = thread::spawn(move || drop(other));
        let last = observer.clone();
        drop(observer);
        assert!(last.upgrade().is_none());
        release.join().unwrap();
        assert!(last.upgrade().is_none());
    });
}

mod admission {
    use super::{storage::remove, sync::Mutex, thread, Arc};

    const END: usize = usize::MAX;
    include!("../../src/admission_steps.rs");
    include!("../../src/admission_links.rs");
    macro_rules! queue_items {
        ($($item:item)*) => { $($item)* };
    }
    admission_links!(queue_items);

    #[test]
    fn stealing_around_a_reused_owner_hole_preserves_the_pin() {
        loom::model(|| {
            let mut entries = AdmissionDeque::with_capacity(3);
            entries.push_back(Box::new(1u8), true);
            entries.push_back(Box::new(2), false);
            entries.push_back(Box::new(3), true);
            let shared = Arc::new(Mutex::new(entries));
            let other = shared.clone();
            let thief = thread::spawn(move || other.lock().unwrap().steal().unwrap());
            let owner = shared.lock().unwrap().pop_front().unwrap();
            assert_eq!(*owner, 1);
            shared.lock().unwrap().push_back(Box::new(4), true);
            let stolen = thief.join().unwrap();
            let mut queue = shared.lock().unwrap();
            assert_eq!(queue.len(), 2);
            let last = queue.steal().unwrap();
            assert!(matches!((*stolen, *last), (3, 4) | (4, 3)));
            assert!(queue.steal().is_none());
            assert_eq!(queue.pop_front().as_deref(), Some(&2));
            assert!(queue.is_empty());
        });
    }

    include!("../../../verus-async/src/remote.rs");
    macro_rules! live_item {
        ($arm:item $disarm:item $withdraw:item $pair:item $resolve:item $transfer:item $release:item) => {
            $transfer
        };
    }
    remote_steps!(live_item);

    #[test]
    fn pinned_destination_races_transfer_under_paired_locks() {
        loom::model(|| {
            let mut entries = AdmissionDeque::with_capacity(2);
            entries.push_back(1u8, true);
            entries.push_back(2, false);
            let source = Arc::new(Mutex::new((entries, 2usize)));
            let destination = Arc::new(Mutex::new((AdmissionDeque::with_capacity(1), 0usize)));
            let first = source.clone();
            let second = destination.clone();
            let thief = thread::spawn(move || {
                let mut src = first.lock().unwrap();
                let mut dst = second.lock().unwrap();
                if !dst.0.is_empty() {
                    return None;
                }
                let item = src.0.steal().unwrap();
                transfer_live(&mut src.1, &mut dst.1);
                Some(item)
            });
            {
                let mut dst = destination.lock().unwrap();
                dst.0.push_back(3u8, false);
                dst.1 += 1;
            }
            let stolen = thief.join().unwrap();
            let mut src = source.lock().unwrap();
            let mut dst = destination.lock().unwrap();
            assert_eq!(src.1 + dst.1, 3);
            assert_eq!(src.1, src.0.len());
            assert_eq!(dst.1, dst.0.len() + usize::from(stolen.is_some()));
            assert_eq!(stolen.or_else(|| src.0.steal()), Some(1));
            assert_eq!(src.0.pop_front(), Some(2));
            assert!(src.0.is_empty());
            assert_eq!(dst.0.pop_front(), Some(3));
            assert!(dst.0.is_empty());
        });
    }
}
