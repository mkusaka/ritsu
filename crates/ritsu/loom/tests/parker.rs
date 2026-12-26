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
