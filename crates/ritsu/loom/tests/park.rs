//! Model the single-owner Queue::wait and Queue::publish in executor.rs.
#![forbid(unsafe_code)]

use loom::sync::{Arc, Condvar, Mutex};
use loom::thread;

include!("../../src/turn.rs");
macro_rules! items {
    ($($i:item)*) => { $($i)* };
}
define_turn!(items);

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

    fn wait(&self) -> Turn {
        let mut ready = self.ready.lock().unwrap();
        loop {
            match choose(ready.root, ready.queued) {
                Turn::Park => {
                    ready.parked = true;
                    ready = self.available.wait(ready).unwrap();
                    ready.parked = false;
                }
                Turn::Task => {
                    ready.queued = false;
                    return Turn::Task;
                }
                Turn::Root => {
                    ready.root = false;
                    return Turn::Root;
                }
            }
        }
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
        let turn = queue.wait();
        let consumed_root = matches!(turn, Turn::Root);
        let consumed_task = matches!(turn, Turn::Task);
        assert!(consumed_root || consumed_task);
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
        assert!(!(consumed_task && ready.queued));
        assert_eq!(
            consumed_task || ready.queued,
            events.contains(&Event::Enqueue)
        );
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
