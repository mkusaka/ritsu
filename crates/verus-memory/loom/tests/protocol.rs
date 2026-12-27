#![forbid(unsafe_code)]

use loom::sync;
use loom::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use loom::sync::Arc;
use loom::thread;

// Compile the same slot code against Loom synchronization primitives.
#[path = "../../src/slot.rs"]
mod slot;
#[path = "../../src/transitions.rs"]
mod transitions;
use slot::oneshot;
use transitions::TryTakeError;

fn message_passing(publish: Ordering, observe: Ordering) {
    loom::model(move || {
        let pair = Arc::new((AtomicUsize::new(0), AtomicBool::new(false)));
        let writer = Arc::clone(&pair);
        let sender = thread::spawn(move || {
            writer.0.store(42, Ordering::Relaxed);
            writer.1.store(true, publish);
        });
        // Joining before observing would introduce another synchronization edge.
        if pair.1.load(observe) {
            assert_eq!(pair.0.load(Ordering::Relaxed), 42, "stale payload");
        }
        sender.join().unwrap();
    });
}

#[test]
fn release_acquire_publishes_payload() {
    message_passing(Ordering::Release, Ordering::Acquire);
}

#[test]
#[should_panic(expected = "stale payload")]
fn relaxed_control_exposes_stale_read() {
    message_passing(Ordering::Release, Ordering::Relaxed);
}

#[test]
fn racing_take_preserves_committed_payload() {
    loom::model(|| {
        let (tx, rx) = oneshot();
        let sender = thread::spawn(move || tx.publish(42));
        let first = rx.try_take();
        sender.join().unwrap().unwrap();
        match first {
            Err(TryTakeError::Empty) => assert_eq!(rx.try_take(), Ok(42)),
            result => assert_eq!(result, Ok(42)),
        }
        assert_eq!(rx.try_take(), Err(TryTakeError::Closed));
    });
}

#[test]
fn competing_receivers_cannot_duplicate_a_value() {
    loom::model(|| {
        let (tx, rx) = oneshot();
        tx.publish(42).unwrap();
        let first = Arc::new(rx);
        let second = Arc::clone(&first);
        let other = thread::spawn(move || second.try_take());
        let outcomes = [first.try_take(), other.join().unwrap()];
        assert!(outcomes.contains(&Ok(42)));
        assert!(outcomes.contains(&Err(TryTakeError::Closed)));
    });
}

#[test]
fn concurrent_close_drops_payload_once() {
    struct Payload(Arc<AtomicUsize>);
    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    loom::model(|| {
        let drops = Arc::new(AtomicUsize::new(0));
        let payload = Payload(Arc::clone(&drops));
        let (tx, rx) = oneshot();
        let sender = thread::spawn(move || drop(tx.publish(payload)));
        drop(rx);
        sender.join().unwrap();
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    });
}

#[test]
fn racing_abandonment_never_produces_a_payload() {
    loom::model(|| {
        let (tx, rx) = oneshot::<u32>();
        let sender = thread::spawn(move || drop(tx));
        assert!(matches!(
            rx.try_take(),
            Err(TryTakeError::Empty | TryTakeError::Closed)
        ));
        sender.join().unwrap();
        assert_eq!(rx.try_take(), Err(TryTakeError::Closed));
    });
}

#[test]
fn shared_observer_never_signals_before_resolution() {
    struct Flag(AtomicBool);
    impl slot::Observer for Flag {
        fn notify(&self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    for abandon in [false, true] {
        loom::model(move || {
            let (tx, rx) = slot::observed(Flag(AtomicBool::new(false)));
            let t = thread::spawn(move || {
                if abandon {
                    drop(tx)
                } else {
                    tx.publish(42).unwrap()
                }
            });
            let notified = rx.observer().0.load(Ordering::Relaxed);
            let first = rx.try_take();
            if notified {
                assert_ne!(first, Err(TryTakeError::Empty));
            }
            t.join().unwrap();
            assert!(rx.observer().0.load(Ordering::Relaxed));
            let value = if first == Err(TryTakeError::Empty) {
                rx.try_take()
            } else {
                first
            };
            assert_eq!(
                value,
                if abandon {
                    Err(TryTakeError::Closed)
                } else {
                    Ok(42)
                }
            );
        });
    }
}
