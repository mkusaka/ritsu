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

struct Relay {
    notified: bool,
    waiting: [bool; 2],
    selected: Option<usize>,
}

#[test]
fn busy_peer_can_claim_after_idle_or_receive_the_drivers_turn() {
    loom::model(|| {
        // Clone 0 has claimed a poll and installed its observer.
        let polling = Arc::new(Mutex::new(true));
        let relay = Arc::new(Mutex::new(Relay {
            notified: false,
            waiting: [true, false],
            selected: None,
        }));
        let contender = {
            let polling = polling.clone();
            let relay = relay.clone();
            thread::spawn(move || {
                let mut busy = polling.lock().unwrap();
                let mut relay = relay.lock().unwrap();
                relay.waiting[1] = true;
                if *busy || !std::mem::take(&mut relay.notified) {
                    return false;
                }
                relay.selected = None;
                *busy = true;
                true
            })
        };
        // The driver self-wakes and returns Pending, then gets dropped.
        {
            let mut state = relay.lock().unwrap();
            state.notified = true;
            assert!(std::mem::take(&mut state.waiting[0]));
            state.selected = Some(0);
        }
        *polling.lock().unwrap() = false;
        {
            let mut state = relay.lock().unwrap();
            if state.notified && state.selected == Some(0) {
                state.selected = std::mem::take(&mut state.waiting[1]).then_some(1);
            }
        }
        let claimed = contender.join().unwrap();
        let state = relay.lock().unwrap();
        assert_eq!(claimed, !state.notified);
        assert_eq!(state.selected, (!claimed).then_some(1));
        assert_eq!(state.waiting[1], claimed);
    });
}
