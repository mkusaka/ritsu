//! Model the single-owner Queue::wait and Queue::publish in executor.rs.
#![forbid(unsafe_code)]

use loom::sync::{Arc, Condvar, Mutex};
use loom::thread;

#[path = "../../src/turn.rs"]
mod turn;
use turn::{choose, Turn};
macro_rules! items {
    ($($i:item)*) => { $($i)* };
}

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

include!("../../src/notify_steps.rs");
notify_steps!(items);

#[test]
fn delayed_notifier_cannot_lose_work_when_owner_reparks() {
    loom::model(|| {
        let queue = Arc::new(Queue {
            ready: Mutex::new(Ready::default()),
            available: Condvar::new(),
        });
        let signal = Arc::new(Mutex::new(false));
        let remote = signal.clone();
        let schedule = queue.clone();
        let publisher = thread::spawn(move || {
            let mut state = remote.lock().unwrap();
            *state = true;
            let parked = {
                let mut q = schedule.ready.lock().unwrap();
                q.queued = true;
                q.parked
            };
            let due = after_release(state, parked.then_some(schedule));
            let due = after_release(remote, due);
            if let Some(owner) = due {
                owner.available.notify_one();
                owner.publish(Event::WakeRoot);
            }
            parked
        });
        // A second publication can occur before this owner reacquires.
        let first = queue.wait();
        if matches!(first, Turn::Root) {
            assert!(matches!(queue.wait(), Turn::Task));
        }
        assert!(*signal.lock().unwrap());
        let parked = publisher.join().unwrap();
        if parked && matches!(first, Turn::Task) {
            assert!(matches!(queue.wait(), Turn::Root));
        }
        assert!(!queue.ready.lock().unwrap().queued);
    });
}
