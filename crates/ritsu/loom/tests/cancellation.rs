//! Model CancellationToken::cancel and cancelled in src/sync.rs.
//! Trust Event to serialize registration with notification, synchronize
//! a late registration with an earlier notify, and retain a notification
//! for a registered listener until it is polled. A notify before listen
//! leaves no credit. This model covers one waiter and no executor logic.
#![forbid(unsafe_code)]

use loom::sync::atomic::{AtomicBool, Ordering};
use loom::sync::{Arc, Mutex};
use loom::thread;

#[derive(Default)]
struct Flag {
    cancelled: AtomicBool,
    // None means no listener. Some(true) means the listener was notified.
    listener: Mutex<Option<bool>>,
}

impl Flag {
    fn cancel(&self) -> bool {
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return false;
        }
        if let Some(notified) = self.listener.lock().unwrap().as_mut() {
            *notified = true;
        }
        true
    }

    fn needs_notification(&self, recheck: bool) -> bool {
        if self.cancelled.load(Ordering::Acquire) {
            return false;
        }
        *self.listener.lock().unwrap() = Some(false);
        // Release the listener lock before rechecking, as listen() does.
        !recheck || !self.cancelled.load(Ordering::Acquire)
    }
}

fn check_registration(recheck: bool) {
    loom::model(move || {
        let flag = Arc::new(Flag::default());
        let writer = Arc::clone(&flag);
        let notifier = thread::spawn(move || writer.cancel());

        // Decide whether to await before join introduces synchronization.
        let waiting = flag.needs_notification(recheck);
        assert!(notifier.join().unwrap());
        if waiting {
            assert_eq!(
                *flag.listener.lock().unwrap(),
                Some(true),
                "lost cancellation notification"
            );
        }
        assert!(!flag.cancel());
        assert!(!flag.needs_notification(true));
    });
}

#[test]
fn cancellation_races_listener_registration() {
    check_registration(true);
}

#[test]
#[should_panic(expected = "lost cancellation notification")]
fn missing_recheck_can_strand_a_listener() {
    check_registration(false);
}
