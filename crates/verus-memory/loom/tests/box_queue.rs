#![cfg(target_has_atomic = "64")]
use loom::{sync, thread};
use sync::Arc;
mod strong {
    include!("../../src/strong.rs");
}
mod queue {
    include!("../../src/box_queue.rs");

    type ClaimedQueue = BoxQueue<u8>;
    include!("support/claimed.rs");

    pub fn mask<T>(queue: &BoxQueue<T>) -> u8 {
        queue.0.free.load(Ordering::Acquire)
    }

    type PausedCell<T> = Cell<T>;
    include!("support/paused.rs");

    #[test]
    fn close_after_snapshot_forwards_the_sealed_word_before_rollback() {
        use super::{thread, Arc};
        use std::cell::Cell as Counter;

        for local in [false, true] {
            loom::model(move || {
                let q = Arc::new(BoxQueue::new());
                let id = q.0.reserve().unwrap();
                let value = Box::new(42u8);
                let address = std::ptr::from_ref(value.as_ref());
                q.0.cells[id].store(value);

                // Pause apply_word after its load but before its first CAS.
                // The second step must use the actual winner of that CAS.
                let calls = Counter::new(0);
                let accepted = q.0.fifo.apply_word(|word| {
                    let step = push_word(word, id as u8, local);
                    match calls.get() {
                        0 => {
                            assert_eq!(word, 0);
                            assert!(step.1);
                            let closer = q.clone();
                            assert!(thread::spawn(move || closer.close()).join().unwrap());
                        }
                        1 => assert_eq!((word, step), (8u64 << 56, (word, false))),
                        _ => panic!("a sealed snapshot cannot need another CAS"),
                    }
                    calls.set(calls.get() + 1);
                    step
                });
                assert!(!accepted);
                assert_eq!(calls.get(), 2);
                assert!(q.try_pop().is_none());
                assert_eq!(mask(&q), 254);
                let returned = q.0.release(id);
                assert_eq!(address, std::ptr::from_ref(returned.as_ref()));
                assert_eq!(*returned, 42);
                assert_eq!(mask(&q), 255);
                assert!(q.0.reserve().is_none());
            });
        }
    }

    #[test]
    fn counted_loan_survives_predecessor_release_during_rollback() {
        use super::{strong::Strong, sync::atomic::AtomicUsize, thread, Arc};

        struct Probe(Arc<AtomicUsize>);
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        loom::model(|| {
            let drops = Arc::new(AtomicUsize::new(0));
            let owner = Strong::new(Probe(drops.clone()));
            let peer = owner.clone();
            assert!(peer.clone().release_if_shared().is_ok());
            let queue = BoxQueue::new();
            assert!(queue.try_push(Box::new(owner)).is_ok());
            let prior = queue.try_pop().unwrap();
            let index = queue.0.reserve().unwrap();
            assert_eq!(index, 0);
            queue.0.cells[index].store(Box::new(peer));

            let worker = thread::spawn(move || drop(prior));
            assert!(queue.close());
            assert_eq!(queue.0.fifo.try_push(index as u8), Err(index as u8));
            let returned = queue.0.release(index);
            let loan = &**returned;
            assert_eq!(mask(&queue), 255);
            drop(queue);
            worker.join().unwrap();
            assert_eq!(returned.strong_count(), 1);
            assert_eq!(loan.0.load(Ordering::Relaxed), 0);
            drop(returned);
            assert_eq!(drops.load(Ordering::Relaxed), 1);
        });
    }

    #[test]
    fn helper_seal_races_rollback_of_a_staged_pointer() {
        use super::{thread, Arc};
        loom::model(|| {
            let q = Arc::new(BoxQueue::new());
            q.try_push_local(Box::new(1)).unwrap();
            q.try_push(Box::new(2)).unwrap();
            let value = Box::new(3);
            let address = std::ptr::from_ref(value.as_ref());

            // Stop one producer just before publication and one closer
            // between its FIFO and free-mask operations.
            let index = q.0.reserve().unwrap();
            q.0.cells[index].store(value);
            assert!(q.0.fifo.close());
            assert_eq!(mask(&q), 0b0111_1000);

            let helper = q.clone();
            let task = thread::spawn(move || helper.close());
            assert_eq!(q.0.fifo.try_push(index as u8), Err(index as u8));
            let returned = q.0.release(index);
            assert_eq!(address, std::ptr::from_ref(returned.as_ref()));
            assert!(!task.join().unwrap());

            assert_eq!(mask(&q), 0b1111_1100);
            assert!(q.0.reserve().is_none());
            assert!(q.try_steal().is_none());
            assert_eq!(q.try_pop(), Some(Box::new(1)));
            assert_eq!(q.try_pop(), Some(Box::new(2)));
            assert!(q.try_pop().is_none());
            assert_eq!(mask(&q), 255);
        });
    }

    #[test]
    fn last_slot_rejects_two_publishers_while_mask_seal_is_paused() {
        use super::{thread, Arc};

        loom::model(|| {
            let q = Arc::new(BoxQueue::new());
            for item in 0..6 {
                q.try_push_local(Box::new(item)).unwrap();
            }
            let first = Box::new(6);
            let address = std::ptr::from_ref(first.as_ref());
            let slot = q.0.reserve().unwrap();
            assert_eq!(slot, 6);
            q.0.cells[slot].store(first);
            assert!(q.0.fifo.close());

            let peer = q.clone();
            let worker = thread::spawn(move || {
                let next = Box::new(7);
                let identity = std::ptr::from_ref(next.as_ref());
                let back = peer.try_push_local(next).unwrap_err();
                assert_eq!(identity, std::ptr::from_ref(back.as_ref()));
                back
            });
            assert_eq!(q.0.fifo.try_push(6), Err(6));
            let prior = q.0.release(slot);
            let second = worker.join().unwrap();
            assert_eq!(address, std::ptr::from_ref(prior.as_ref()));
            assert_eq!((*prior, *second), (6, 7));
            assert_eq!(mask(&q), 64);
            assert!(!q.close());
            for item in 0..6 {
                assert_eq!(q.try_pop(), Some(Box::new(item)));
            }
            assert!(q.is_empty());
            assert_eq!(mask(&q), 255);
        });
    }
}
use queue::BoxQueue;

#[test]
fn racing_consumers_claim_exactly_once() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        assert_eq!(BoxQueue::<usize>::CAPACITY, 7);
        q.try_push(Box::new(42usize)).unwrap();
        let other = q.clone();
        let h = thread::spawn(move || other.try_pop());
        let a = q.try_pop();
        let b = h.join().unwrap();
        assert_eq!(a.is_some(), b.is_none());
        assert_eq!(*a.or(b).unwrap(), 42);
        q.try_push(Box::new(9)).unwrap();
        assert_eq!(*q.try_pop().unwrap(), 9);
    });
}

#[test]
fn concurrent_publication_retains_both_values() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        let other = q.clone();
        let h = thread::spawn(move || other.try_push(Box::new(1)).unwrap());
        q.try_push(Box::new(2)).unwrap();
        h.join().unwrap();
        let a = *q.try_pop().unwrap();
        let b = *q.try_pop().unwrap();
        assert_eq!(a + b, 3);
        assert_ne!(a, b);
    });
}

#[test]
fn reuse_cannot_hide_the_first_publication() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        q.try_push(Box::new(3)).unwrap();
        let producer = q.clone();
        let h = thread::spawn(move || producer.try_push(Box::new(8)).unwrap());
        assert_eq!(*q.try_pop().unwrap(), 3);
        let observed = q.try_pop();
        h.join().unwrap();
        assert_eq!(*observed.or_else(|| q.try_pop()).unwrap(), 8);
        assert!(q.try_pop().is_none());
    });
}

#[test]
fn close_races_publication_and_observer_steal() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        q.try_push_local(Box::new(7)).unwrap();
        let producer = q.clone();
        let task = thread::spawn(move || producer.try_push(Box::new(9)));
        let thief = q.clone();
        let stolen = thread::spawn(move || thief.try_steal());
        assert!(q.close());
        assert!(q.is_closed());
        assert!(q.try_steal().is_none());
        let returned = task.join().unwrap().err();
        let claimed = stolen.join().unwrap();
        assert_eq!(q.try_pop().map(|b| *b), Some(7));
        let leftover = q.try_pop();
        let values: Vec<_> = [returned, claimed, leftover]
            .into_iter()
            .flatten()
            .map(|b| *b)
            .collect();
        assert_eq!(values, [9]);
        assert_eq!(q.len(), 0);
        assert!(q.is_empty());
    });
}

#[test]
fn opposing_claims_on_the_last_movable_ticket() {
    use queue::IndexQueue;
    loom::model(|| {
        let q = Arc::new(IndexQueue::new());
        assert_eq!(IndexQueue::CAPACITY, 7);
        q.try_push(127).unwrap();
        assert!(q.has_movable());
        let thief = q.clone();
        let task = thread::spawn(move || thief.try_steal());
        let mine = q.try_pop();
        let theirs = task.join().unwrap();
        assert_ne!(mine.is_some(), theirs.is_some());
        assert_eq!(mine.or(theirs), Some(127));
        q.try_push_local(127).unwrap();
        assert!(!q.has_movable());
        assert!(q.try_steal().is_none());
        assert_eq!(q.try_pop(), Some(127));
    });
}

#[test]
fn stale_candidate_after_same_word_slot_reuse() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        q.try_push(Box::new(1)).unwrap();
        let thief = q.clone();
        let task = thread::spawn(move || thief.try_steal());
        let first = q.try_pop();
        // The lowest free ID can be reused, restoring the ticket word
        // while the thief still holds its snapshot of the old publication.
        q.try_push(Box::new(2)).unwrap();
        let mut values: Vec<_> = [first, task.join().unwrap(), q.try_pop()]
            .into_iter()
            .flatten()
            .map(|b| *b)
            .collect();
        values.sort_unstable();
        assert_eq!(values, [1, 2]);
        assert!(q.is_empty());
    });
}

#[test]
fn priority_and_newest_claim_opposite_ends_without_moving_pins() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        q.try_push_local(Box::new(0)).unwrap();
        q.try_push(Box::new(1)).unwrap();
        q.try_push_local(Box::new(2)).unwrap();
        q.try_push(Box::new(3)).unwrap();
        let peer = q.clone();
        let oldest = thread::spawn(move || peer.try_steal_oldest());
        assert_eq!(q.try_steal(), Some(Box::new(3)));
        assert_eq!(oldest.join().unwrap(), Some(Box::new(1)));
        assert!(q.try_steal_oldest().is_none());
        assert_eq!(q.try_pop(), Some(Box::new(0)));
        assert_eq!(q.try_pop(), Some(Box::new(2)));
        assert!(q.is_empty());
    });
}

#[test]
fn seal_excludes_new_reservations_and_accepts_all_credit_returns() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        q.try_push(Box::new(1)).unwrap();
        let peer = q.clone();
        let worker = thread::spawn(move || peer.try_push(Box::new(2)));
        assert!(q.close());
        assert!(queue::mask(&q) >= 128);
        assert_eq!(q.try_push(Box::new(3)), Err(Box::new(3)));
        assert_eq!(q.try_pop(), Some(Box::new(1)));
        if worker.join().unwrap().is_ok() {
            assert_eq!(q.try_pop(), Some(Box::new(2)));
        }
        assert_eq!(queue::mask(&q), 255);
        assert!(!q.close());
        assert_eq!(queue::mask(&q), 255);
    });
}

#[test]
fn exclusive_drop_after_close_keeps_returned_box_alive() {
    use sync::atomic::{AtomicUsize, Ordering::Relaxed};
    struct Probe(Arc<AtomicUsize>);
    impl Drop for Probe {
        fn drop(&mut self) {
            assert_eq!(self.0.fetch_add(1, Relaxed), 0);
        }
    }
    loom::model(|| {
        let pinned = Arc::new(AtomicUsize::new(0));
        let movable = Arc::new(AtomicUsize::new(0));
        let queue = Arc::new(BoxQueue::new());
        assert!(queue
            .try_push_local(Box::new(Probe(pinned.clone())))
            .is_ok());
        let producer = queue.clone();
        let value = Box::new(Probe(movable.clone()));
        let worker = thread::spawn(move || producer.try_push(value).err());
        let stolen = queue.try_steal_oldest();
        assert!(queue.close());
        drop(queue);
        let rejected = worker.join().unwrap();
        assert!(stolen.is_none() || rejected.is_none());
        assert_eq!(pinned.load(Relaxed), 1);
        let saved = stolen.or(rejected);
        assert_eq!(movable.load(Relaxed), usize::from(saved.is_none()));
        drop(saved);
        assert_eq!(movable.load(Relaxed), 1);
    });
}

#[test]
fn stale_thief_cannot_claim_a_pinned_replacement() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        q.try_push(Box::new(1)).unwrap();
        let thief = q.clone();
        let task = thread::spawn(move || thief.try_steal());
        let first = q.try_pop();
        q.try_push_local(Box::new(2)).unwrap();
        let stolen = task.join().unwrap();
        assert_ne!(first.is_some(), stolen.is_some());
        assert_eq!(first.or(stolen), Some(Box::new(1)));
        assert!(q.try_steal().is_none());
        assert_eq!(q.try_pop(), Some(Box::new(2)));
        assert!(q.try_pop().is_none());
    });
}

#[test]
fn equal_addresses_do_not_merge_racing_claims() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // The counter observes drops after join. It never orders a queue operation.
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    #[repr(align(128))]
    struct Marker;
    impl Drop for Marker {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }

    loom::model(|| {
        DROPS.store(0, Ordering::Relaxed);
        let q = Arc::new(BoxQueue::new());
        assert!(q.try_push_local(Box::new(Marker)).is_ok());
        assert!(q.try_push(Box::new(Marker)).is_ok());
        let remote = q.clone();
        let thief = thread::spawn(move || remote.try_steal().unwrap());
        let local = q.try_pop().unwrap();
        let other = thief.join().unwrap();
        assert!(std::ptr::eq(local.as_ref(), other.as_ref()));
        assert_eq!(queue::mask(&q), 127);

        // Reuse the first slot before spending the outstanding local receipt.
        assert!(q.try_push(other).is_ok());
        drop(q);
        assert_eq!(DROPS.load(Ordering::Relaxed), 1);
        drop(local);
        assert_eq!(DROPS.load(Ordering::Relaxed), 2);
    });
}

#[test]
fn a_full_queue_reuses_only_the_slot_of_the_detached_box() {
    loom::model(|| {
        let q = Arc::new(BoxQueue::new());
        for id in 0..7 {
            q.try_push(Box::new(id)).unwrap();
        }
        assert_eq!(queue::mask(&q), 0);
        let peer = q.clone();
        let race = thread::spawn(move || peer.try_push(Box::new(7)));
        let prior = q.try_pop().unwrap();
        if let Err(retry) = race.join().unwrap() {
            assert_eq!(queue::mask(&q), 1);
            q.try_push(retry).unwrap();
        }
        assert_eq!(queue::mask(&q), 0);
        assert_eq!(*prior, 0);
        drop(prior);
        assert_eq!(*q.try_steal().unwrap(), 7);
        for id in 1..7 {
            assert_eq!(*q.try_pop().unwrap(), id);
        }
        assert_eq!(queue::mask(&q), 127);
    });
}

#[test]
fn counted_steal_racing_close_preserves_the_sealed_balance() {
    use strong::Strong;
    use sync::atomic::{AtomicUsize, Ordering};

    struct Probe(Arc<AtomicUsize>);
    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    for oldest in [false, true] {
        loom::model(move || {
            let drops = Arc::new(AtomicUsize::new(0));
            let root = Strong::new(Probe(drops.clone()));
            let queue = Arc::new(BoxQueue::new());
            assert!(queue.try_push_local(Box::new(root.clone())).is_ok());
            for _ in 0..2 {
                assert!(queue.try_push(Box::new(root.clone())).is_ok());
            }
            let peer = queue.clone();
            let thief = thread::spawn(move || {
                let item = if oldest {
                    peer.try_steal_oldest()
                } else {
                    peer.try_steal()
                };
                item.is_some()
            });
            assert!(queue.close());
            let pinned = queue.try_pop().unwrap();
            let won = thief.join().unwrap();
            assert_eq!(queue.len(), 2 - usize::from(won));
            assert_eq!(root.strong_count(), queue.len() + 2);
            let loan = &**pinned;
            drop(queue);
            assert_eq!(root.strong_count(), 2);
            drop(root);
            assert_eq!(loan.0.load(Ordering::Relaxed), 0);
            drop(pinned);
            assert_eq!(drops.load(Ordering::Relaxed), 1);
        });
    }
}

#[test]
fn racing_closers_return_the_first_box_once() {
    for pinned in [false, true] {
        loom::model(move || {
            let q = Arc::new(BoxQueue::new());
            let peer = q.clone();
            let value = Box::new(42);
            let original = std::ptr::from_ref(value.as_ref());
            let publisher = thread::spawn(move || {
                let rejected = if pinned {
                    peer.try_push_local(value).err()
                } else {
                    peer.try_push(value).err()
                };
                (rejected, peer.close())
            });
            let won = q.close();
            let claimed = q.try_pop();
            let (rejected, other) = publisher.join().unwrap();
            assert_ne!(won, other);
            assert_ne!(rejected.is_some(), claimed.is_some());
            let returned = rejected.or(claimed).unwrap();
            assert_eq!(original, std::ptr::from_ref(returned.as_ref()));
            assert!(!q.close());
            assert!(q.try_pop().is_none());
            assert_eq!(queue::mask(&q), 255);
        });
    }
}

#[test]
fn duplicate_public_ids_keep_their_affinity_across_competing_claims_and_close() {
    use queue::IndexQueue;

    loom::model(|| {
        let queue = Arc::new(IndexQueue::new());
        queue.try_push_local(127).unwrap();
        queue.try_push(127).unwrap();
        queue.try_push_local(16).unwrap();
        queue.try_push(127).unwrap();

        let peer = queue.clone();
        let oldest = thread::spawn(move || peer.try_steal_oldest());
        assert_eq!(queue.try_steal(), Some(127));
        assert!(queue.close());
        let claimed = oldest.join().unwrap();

        assert_eq!(queue.try_push(255), Err(255));
        assert!(queue.try_steal().is_none());
        assert!(!queue.has_movable());
        assert_eq!(queue.try_pop(), Some(127));
        if let Some(id) = claimed {
            assert_eq!(id, 127);
        } else {
            assert_eq!(queue.try_pop(), Some(127));
        }
        assert_eq!(queue.try_pop(), Some(16));
        assert!(queue.is_empty());
    });
}

#[test]
fn queue_only_final_release_observes_both_retiring_threads() {
    use strong::Strong;
    use sync::atomic::{AtomicUsize, Ordering};

    struct Probe(Arc<[AtomicUsize; 4]>);
    impl Drop for Probe {
        fn drop(&mut self) {
            let seen = self.0[0].load(Ordering::Relaxed) | self.0[1].load(Ordering::Relaxed);
            self.0[2].store(seen, Ordering::Relaxed);
            self.0[3].fetch_add(1, Ordering::Relaxed);
        }
    }

    loom::model(|| {
        let flags = Arc::new(std::array::from_fn(|_| AtomicUsize::new(0)));
        let queue = BoxQueue::new();
        let root = Strong::new(Probe(flags.clone()));
        assert!(queue.try_push_local(Box::new(root.clone())).is_ok());
        assert!(queue.try_push(Box::new(root)).is_ok());
        let detached = queue.try_steal().unwrap();
        assert!(queue.close());
        let thief = thread::spawn(move || {
            detached.0[0].store(1, Ordering::Relaxed);
            drop(detached);
        });
        flags[1].store(2, Ordering::Relaxed);
        drop(queue);
        thief.join().unwrap();
        assert_eq!(flags[2].load(Ordering::Relaxed), 3);
        assert_eq!(flags[3].load(Ordering::Relaxed), 1);
    });
}
