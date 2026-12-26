//! Read the carried view before joining either worker. The payload has
//! no ordering of its own. It travels through publication and lease reuse.
#![cfg(target_has_atomic = "64")]
use loom::sync;
#[allow(dead_code)]
mod queue {
    include!("../../src/box_queue.rs");
}
mod lease {
    use super::queue::IndexQueue;
    use loom::{
        sync::{
            atomic::{AtomicU8, Ordering},
            Arc,
        },
        thread,
    };
    include!("../../../ritsu/src/runtime/seat.rs");
    type Lanes = Vec<Lane>;
    fn released(_: &Lanes) {}

    fn transferred() {
        loom::model(|| {
            let signal = Arc::new(AtomicU8::new(0));
            let queue = Arc::new(vec![Lane::new(1)]);
            let lanes = Arc::new(vec![Lane::new(1)]);
            let destination = Lease::claim(&lanes, advance(0, lanes.len())).unwrap();
            let written = signal.clone();
            let offered = queue.clone();
            let producer = thread::spawn(move || {
                written.store(41, Ordering::Relaxed);
                offered[0].ready.try_push(0).unwrap();
            });
            let retired = Arc::new(AtomicU8::new(0));
            let task = retired.clone();
            let thief = thread::spawn(move || {
                let stole = queue[0].ready.try_steal().is_some();
                if stole {
                    task.store(1, Ordering::Relaxed);
                }
                drop(destination);
                stole
            });
            let observed = Lease::claim(&lanes, 0).map(|next| {
                assert_eq!(next.position, 0);
                (
                    retired.load(Ordering::Relaxed),
                    signal.load(Ordering::Relaxed),
                )
            });
            producer.join().unwrap();
            let stole = thief.join().unwrap();
            if let Some((marker, payload)) = observed {
                assert_eq!(marker, u8::from(stole));
                if stole {
                    assert_eq!(payload, 41);
                }
            }
        });
    }

    #[test]
    fn stolen_task_carries_initialization_to_the_next_lease() {
        transferred();
    }

    fn retirement(relaxed: bool) {
        loom::model(move || {
            let lanes = Arc::new(vec![Lane::new(1)]);
            let current = Lease::claim(&lanes, 0).unwrap();
            let signal = Arc::new(AtomicU8::new(0));
            let written = signal.clone();
            let prior = thread::spawn(move || {
                written.store(1, Ordering::Relaxed);
                drop(current);
            });
            let lease = if relaxed {
                None
            } else {
                Lease::claim(&lanes, 0)
            };
            let next = if relaxed {
                let free = &lanes[0].free;
                let old = free.load(Ordering::Relaxed);
                IndexQueue::reserve_mask(old).is_some_and(|(_, new)| {
                    free.compare_exchange(old, new, Ordering::Relaxed, Ordering::Relaxed)
                        .is_ok()
                })
            } else {
                lease.is_some()
            };
            if next {
                assert_eq!(signal.load(Ordering::Relaxed), 1, "stale retirement");
            }
            prior.join().unwrap();
        });
    }

    #[test]
    fn lease_reuse_sees_retirement() {
        retirement(false);
    }

    #[test]
    #[should_panic(expected = "stale retirement")]
    fn relaxed_lease_reuse_can_lose_retirement() {
        retirement(true);
    }
}
