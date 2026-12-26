use loom::{
    sync::{
        atomic::{AtomicU8, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
};
include!("../../src/primitives/park.rs");

#[test]
fn wake_before_or_during_wait_observes_publication() {
    loom::model(|| {
        let p = Arc::new(ParkState::default());
        let value = Arc::new(AtomicUsize::new(0));
        let other = p.clone();
        let source = value.clone();
        let producer = thread::spawn(move || {
            source.store(42, Ordering::Relaxed);
            other.wake();
        });
        p.park();
        assert_eq!(value.load(Ordering::Relaxed), 42);
        producer.join().unwrap();
        assert_eq!(p.signal.load(Ordering::Acquire), IDLE);
    });
}

#[test]
fn timeout_race_consumes_or_buffers_once() {
    loom::model(|| {
        let p = Arc::new(ParkState::default());
        let other = p.clone();
        let producer = thread::spawn(move || other.wake());
        let got = if p.claim() {
            true
        } else {
            let _guard = p.sleeping.lock().unwrap();
            p.finish()
        };
        producer.join().unwrap();
        assert_ne!(got, p.signal.load(Ordering::Acquire) == SIGNAL);
    });
}

#[test]
fn merged_publishers_store_only_one_token() {
    loom::model(|| {
        let p = Arc::new(ParkState::default());
        let first = p.clone();
        let second = p.clone();
        let a = thread::spawn(move || first.wake());
        let b = thread::spawn(move || second.wake());
        a.join().unwrap();
        b.join().unwrap();
        assert!(p.claim());
        assert_eq!(p.signal.load(Ordering::Acquire), IDLE);
    });
}

#[test]
fn coalesced_release_preserves_earlier_publishers_view() {
    loom::model(|| {
        let parker = Arc::new(ParkState::default());
        let message = Arc::new(AtomicUsize::new(0));
        let producer = {
            let other = parker.clone();
            let value = message.clone();
            thread::spawn(move || {
                value.store(42, Ordering::Relaxed);
                other.wake();
            })
        };
        // A Release RMW alone does not acquire the previous writer's
        // message. A successful claim must acquire that release sequence.
        let old = parker.signal.swap(SIGNAL, Ordering::Release);
        assert!(parker.claim());
        if old == SIGNAL {
            assert_eq!(message.load(Ordering::Relaxed), 42);
        }
        producer.join().unwrap();
    });
}

#[test]
fn old_notification_cannot_consume_the_next_generation() {
    loom::model(|| {
        let p = Arc::new(ParkState::default());
        assert!(!p.claim());
        assert!(p.advertise());
        {
            let _guard = p.sleeping.lock().unwrap();
            assert!(p.finish());
        }
        assert!(!p.claim());
        // The first notifier was delayed between swap and lock. Its
        // notify may now reach the second park, which must recheck.
        let other = p.clone();
        let value = Arc::new(AtomicUsize::new(0));
        let source = value.clone();
        let notifier = thread::spawn(move || {
            other.notify_registered();
            source.store(17, Ordering::Relaxed);
            other.wake();
        });
        let mut guard = p.sleeping.lock().unwrap();
        while p.waiting() {
            guard = p.changed.wait(guard).unwrap();
        }
        assert!(p.finish());
        assert_eq!(value.load(Ordering::Relaxed), 17);
        drop(guard);
        notifier.join().unwrap();
        assert_eq!(p.signal.load(Ordering::Acquire), IDLE);
    });
}

#[test]
fn timeout_or_next_park_acquires_publication_without_join() {
    loom::model(|| {
        let p = Arc::new(ParkState::default());
        let message = Arc::new(AtomicUsize::new(0));
        assert!(!p.claim());
        let producer = {
            let other = p.clone();
            let value = message.clone();
            thread::spawn(move || {
                value.store(42, Ordering::Relaxed);
                other.wake();
            })
        };
        // An expired OS wait returns with the sleep guard held. Only
        // finish decides whether this park has consumed the release.
        let got = {
            let _guard = p.sleeping.lock().unwrap();
            p.finish()
        };
        if !got {
            p.park();
        }
        // Joining first would hide a missing acquisition in this path.
        assert_eq!(message.load(Ordering::Relaxed), 42);
        producer.join().unwrap();
        assert_eq!(p.signal.load(Ordering::Relaxed), IDLE);
    });
}

#[test]
fn coalescing_while_the_sleep_guard_is_held_preserves_publication() {
    loom::model(|| {
        let p = Arc::new(ParkState::default());
        let message = Arc::new(AtomicUsize::new(0));
        assert!(!p.claim());
        let guard = p.sleeping.lock().unwrap();
        let producer = {
            let other = p.clone();
            let value = message.clone();
            thread::spawn(move || {
                value.store(42, Ordering::Relaxed);
                other.wake();
            })
        };
        // Publish a second signal before the timeout swap. If it merges,
        // the peer's notification is still blocked on the sleeping mutex.
        let notify = p.advertise();
        assert!(p.finish());
        if !notify {
            assert_eq!(message.load(Ordering::Relaxed), 42);
        }
        drop(guard);
        if notify {
            p.notify_registered();
        }
        producer.join().unwrap();
    });
}
