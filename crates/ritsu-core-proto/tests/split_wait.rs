//! One socket set (possibly a foreign shard), its private waiter, a busy
//! collector and the closer. Model kernel pop and bell delivery as atomic.
#![cfg(all(feature = "few-cpus", not(miri)))]
use loom::{
    sync::{Arc, Mutex},
    thread,
};

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    SharedBell,
    EdgeOnly,
    SkipForeign,
    HoldGate,
    HideWork,
    IgnoreStop,
}

#[derive(Default)]
struct Driver {
    parked: bool,
    token: bool,
    bell: bool,
    ready: usize,
    detached: usize,
    stopped: bool,
}

fn race(fault: Fault, foreign: bool) {
    if matches!(fault, Fault::HoldGate | Fault::HideWork) {
        return blocked(fault);
    }
    loom::model(move || {
        let driver = Arc::new(Mutex::new(Driver {
            ready: 2,
            ..Driver::default()
        }));
        let waiter = driver.clone();
        let park = thread::spawn(move || {
            let mut d = waiter.lock().unwrap();
            if !d.token {
                d.parked = true;
            }
        });
        let active = driver.clone();
        let scan = thread::spawn(move || {
            let mut d = active.lock().unwrap();
            if d.stopped && fault != Fault::IgnoreStop {
                return None;
            }
            if fault == Fault::SharedBell {
                d.bell = false;
            }
            if !foreign || fault != Fault::SkipForeign {
                d.ready -= 1;
                d.detached += 1;
            }
            // A second batch must still be visible without another arrival.
            let readable = d.ready > 0 && fault != Fault::EdgeOnly;
            Some((d.stopped, d.detached, readable))
        });
        {
            let mut d = driver.lock().unwrap();
            d.token = true;
            d.bell = d.parked;
        }
        thread::yield_now();
        let acknowledged = {
            let mut d = driver.lock().unwrap();
            d.stopped = true;
            d.detached
        };
        park.join().unwrap();
        // Check faults after both joins: a panic in a child can unwind Loom's scheduler.
        if let Some((stopped, detached, readable)) = scan.join().unwrap() {
            assert!(!stopped, "pop after stop acknowledgement");
            assert_eq!(detached, 1, "live foreign shard skipped");
            assert!(readable, "partial drain lost idle readiness");
        }
        let d = driver.lock().unwrap();
        assert!(!d.parked || d.bell, "lost retirement bell");
        assert_eq!(d.detached, acknowledged);
        assert_eq!(d.ready + d.detached, 2);
    });
}

fn blocked(fault: Fault) {
    loom::model(move || {
        let gate = Arc::new(Mutex::new(()));
        let queue = Arc::new(Mutex::new(Vec::new()));
        let (entered, callback) = loom::sync::mpsc::channel();
        let (release, wait) = loom::sync::mpsc::channel();
        let active = gate.clone();
        let own = queue.clone();
        let worker = thread::spawn(move || {
            let mut permit = Some(active.lock().unwrap());
            if fault != Fault::HoldGate {
                drop(permit.take());
            }
            if fault != Fault::HideWork {
                own.lock().unwrap().push(1);
            }
            entered.send(()).unwrap();
            wait.recv().unwrap();
        });
        callback.recv().unwrap();
        let can_stop = gate.try_lock().is_ok();
        let rescued = queue.lock().unwrap().pop();
        release.send(()).unwrap();
        worker.join().unwrap();
        assert!(can_stop, "blocked user holds rescue gate");
        assert_eq!(rescued, Some(1), "blocked user hides runnable");
    });
}

#[test]
fn park_callback_and_shutdown() {
    blocked(Fault::None);
    for foreign in [false, true] {
        race(Fault::None, foreign);
    }
}

macro_rules! reject {
    ($name:ident, $fault:ident, $message:literal) => {
        #[test]
        #[should_panic(expected = $message)]
        fn $name() {
            race(Fault::$fault, true);
        }
    };
}
reject!(steal_bell, SharedBell, "lost retirement bell");
reject!(edge_only, EdgeOnly, "partial drain lost idle readiness");
reject!(own_only, SkipForeign, "live foreign shard skipped");
reject!(block_rescue, HoldGate, "blocked user holds rescue gate");
reject!(private_self_wake, HideWork, "blocked user hides runnable");
reject!(late_scan, IgnoreStop, "pop after stop acknowledgement");
