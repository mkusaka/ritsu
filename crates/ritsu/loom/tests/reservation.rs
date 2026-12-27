//! A blocking reader races the release of an overdue reader's last
//! reservation. Model one item under the channel mutex. The async ticket
//! and callback transfer are checked separately in fair_channel.rs.
use loom::sync::{Arc, Condvar, Mutex};
use loom::thread;
use std::collections::BTreeSet;

include!("../../src/sleeper_steps.rs");

macro_rules! steps {
    ($($item:item)*) => { $($item)* };
}
sleeper_steps!(steps);

struct Queue {
    overdue: BTreeSet<u128>,
    sleepers: usize,
    items: usize,
}

impl Queue {
    fn free(&self) -> usize {
        self.items.saturating_sub(self.overdue.len())
    }
}

#[test]
fn releasing_the_last_reservation_cannot_strand_an_enrolled_reader() {
    loom::model(|| {
        let state = Arc::new((
            Mutex::new(Queue {
                overdue: BTreeSet::from([7]),
                sleepers: 0,
                items: 1,
            }),
            Condvar::new(),
        ));
        let reader = state.clone();
        let child = thread::spawn(move || {
            let (queue, available) = &*reader;
            let mut guard = queue.lock().unwrap();
            loop {
                let free = guard.free();
                if !enroll(&mut guard.sleepers, free, false) {
                    break;
                }
                guard = available.wait(guard).unwrap();
                resume(&mut guard.sleepers);
            }
            assert!(guard.overdue.is_empty());
            assert_eq!(guard.items, 1);
            guard.items -= 1;
        });
        let (queue, available) = &*state;
        let mut guard = queue.lock().unwrap();
        assert!(guard.overdue.remove(&7));
        let notify = signal(guard.sleepers) && guard.free() > 0;
        drop(guard);
        if notify {
            available.notify_one();
        }
        child.join().unwrap();
        let guard = queue.lock().unwrap();
        assert_eq!(guard.items, 0);
        assert_eq!(guard.sleepers, 0);
    });
}
