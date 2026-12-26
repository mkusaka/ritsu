//! Race projections of the cuts checked by scripts/future-cuts.py.
use loom::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
};

#[test]
fn coalescing_or_republishing_a_child_preserves_the_wake() {
    loom::model(|| {
        // The owner popped the initial entry but has not cleared its bit.
        let queued = Arc::new(AtomicBool::new(true));
        let data = Arc::new(AtomicBool::new(false));
        let wake = {
            let queued = queued.clone();
            let data = data.clone();
            thread::spawn(move || {
                data.store(true, Ordering::Relaxed);
                !queued.swap(true, Ordering::AcqRel)
            })
        };
        assert!(queued.swap(false, Ordering::AcqRel));
        let visible = data.load(Ordering::Relaxed);
        let published = wake.join().unwrap();
        assert_eq!(published, queued.load(Ordering::Relaxed));
        assert!(published || visible);
    });
}

#[derive(Default)]
struct Relay {
    notified: bool,
    registered: bool,
    delivered: bool,
}
fn drain(relay: &Mutex<Relay>) {
    let mut relay = relay.lock().unwrap();
    relay.delivered |= std::mem::take(&mut relay.registered);
}

#[test]
fn busy_clone_observes_the_recheck_or_wins_the_next_poll() {
    loom::model(|| {
        let polling = Arc::new(Mutex::new(true));
        let relay = Arc::new(Mutex::new(Relay::default()));
        // The inner future signals before returning Pending.
        relay.lock().unwrap().notified = true;
        let contender = {
            let polling = polling.clone();
            let relay = relay.clone();
            thread::spawn(move || {
                relay.lock().unwrap().registered = true;
                let mut busy = polling.lock().unwrap();
                if *busy {
                    return false;
                }
                assert!(std::mem::take(&mut relay.lock().unwrap().notified));
                *busy = true;
                true
            })
        };
        drain(&relay);
        *polling.lock().unwrap() = false;
        if relay.lock().unwrap().notified {
            drain(&relay);
        }
        let claimed = contender.join().unwrap();
        let relay = relay.lock().unwrap();
        assert_eq!(claimed, !relay.notified);
        assert!(claimed || relay.delivered);
    });
}
