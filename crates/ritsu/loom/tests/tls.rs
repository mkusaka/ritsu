//! Sender polls are serialized. The operation can wake outside that lock.
use loom::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::{
    sync::Arc,
    task::{Wake, Waker},
};

#[path = "../../../ritsu-tls/src/stream/wakers.rs"]
mod wakers;
use wakers::{Side, Wakers};

#[derive(Default)]
struct Signal(AtomicBool);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}

fn race(register_first: bool) {
    loom::model(move || {
        let slots = Arc::new(Wakers::default());
        let writer = Arc::new(Signal::default());
        let reader = Arc::new(Signal::default());
        slots.register(Side::Write, &Waker::from(writer.clone()));
        let ready = Arc::new(Mutex::new(false));
        let notify = {
            let ready = ready.clone();
            let slots = slots.clone();
            loom::thread::spawn(move || {
                *ready.lock().unwrap() = true;
                slots.wake();
            })
        };
        let waker = Waker::from(reader.clone());
        if register_first {
            slots.register(Side::Read, &waker);
        }
        let complete = *ready.lock().unwrap();
        if complete {
            slots.finish(Side::Read);
        } else if !register_first {
            slots.register(Side::Read, &waker);
        }
        notify.join().unwrap();
        assert!(writer.0.load(Ordering::Acquire));
        if !complete {
            assert!(reader.0.load(Ordering::Acquire), "reader stranded");
            // A late registration can also clear the hint even when the
            // callback reached the reader. Isolate the missed callback control.
            if register_first {
                assert!(slots.is_woken());
            }
        }
    });
}

#[test]
fn both_halves_observe_a_send_wake() {
    race(true);
}

#[test]
#[should_panic(expected = "reader stranded")]
fn registering_after_poll_can_miss_the_wake() {
    race(false);
}

#[test]
fn completion_wakes_the_latest_other_half() {
    loom::model(|| {
        let slots = Wakers::default();
        let old = Arc::new(Signal::default());
        let current = Arc::new(Signal::default());
        slots.register(Side::Read, &Waker::from(old.clone()));
        slots.register(Side::Read, &Waker::from(current.clone()));
        slots.register(Side::Write, Waker::noop());
        slots.finish(Side::Write);
        assert!(current.0.load(Ordering::Acquire));
        assert!(!old.0.load(Ordering::Acquire));
    });
}
