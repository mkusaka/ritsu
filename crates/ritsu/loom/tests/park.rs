//! Model the single-owner Queue::wait and Queue::publish in executor.rs.
#![forbid(unsafe_code)]

use loom::sync::{Arc, Condvar, Mutex};
use loom::thread;

#[derive(Default)]
struct Ready {
    root: bool,
    queued: bool,
    parked: bool,
}

struct Queue {
    ready: Mutex<Ready>,
    available: Condvar,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Event {
    WakeRoot,
    Enqueue,
}

impl Queue {
    fn publish(&self, event: Event) {
        let mut ready = self.ready.lock().unwrap();
        match event {
            Event::WakeRoot => ready.root = true,
            Event::Enqueue => ready.queued = true,
        }
        let parked = ready.parked;
        drop(ready);
        if parked {
            self.available.notify_one();
        }
    }

    fn wait(&self) -> bool {
        let mut ready = self.ready.lock().unwrap();
        while !ready.root && !ready.queued {
            ready.parked = true;
            ready = self.available.wait(ready).unwrap();
            ready.parked = false;
        }
        std::mem::take(&mut ready.root)
    }
}

fn check(events: &'static [Event]) {
    loom::model(move || {
        let queue = Arc::new(Queue {
            ready: Mutex::new(Ready::default()),
            available: Condvar::new(),
        });
        let publishers: Vec<_> = events
            .iter()
            .map(|&event| {
                let queue = queue.clone();
                thread::spawn(move || queue.publish(event))
            })
            .collect();

        // Wait before joining. A lost notification leaves the owner blocked.
        let consumed_root = queue.wait();
        if !consumed_root {
            assert!(queue.ready.lock().unwrap().queued);
        }
        for publisher in publishers {
            publisher.join().unwrap();
        }
        let ready = queue.ready.lock().unwrap();
        assert!(!ready.parked);
        assert!(!(consumed_root && ready.root));
        assert_eq!(
            consumed_root || ready.root,
            events.contains(&Event::WakeRoot)
        );
        assert_eq!(ready.queued, events.contains(&Event::Enqueue));
    });
}

#[test]
fn root_wake_races_park() {
    check(&[Event::WakeRoot]);
}

#[test]
fn enqueue_races_park() {
    check(&[Event::Enqueue]);
}

#[test]
fn both_publishers_race_park() {
    check(&[Event::WakeRoot, Event::Enqueue]);
}
