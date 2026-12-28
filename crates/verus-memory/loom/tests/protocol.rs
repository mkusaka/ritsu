#![forbid(unsafe_code)]

use loom::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use loom::sync::Arc;
use loom::thread;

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
