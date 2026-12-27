//! Publish to the root or local task while the owner probes, before it
//! starts probing, or after it commits to a blocking wait.
use loom::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
};
#[path = "../../src/hint_steps.rs"]
mod hint_steps;
#[path = "../../src/notify_steps.rs"]
mod notify_steps;
#[path = "../../src/root_probe.rs"]
mod root_probe;
use hint_steps::probe_again;
use notify_steps::after_release;
use root_probe::{announce, recheck, spin_allowance, OwnerWait};

fn race(root: bool, misses: u16) {
    loom::model(move || {
        let queue = Arc::new((
            Mutex::new((OwnerWait::Running, false, false)),
            Condvar::new(),
            AtomicBool::new(false),
        ));
        let remote = queue.clone();
        let publisher = thread::spawn(move || {
            let mut state = remote.0.lock().unwrap();
            state.1 = root;
            state.2 = !root;
            let (hint, notify) = announce(state.0);
            if hint {
                remote.2.store(true, Ordering::Relaxed);
            }
            let due = after_release(state, notify.then(|| remote.clone()));
            if let Some(owner) = after_release(remote, due) {
                owner.1.notify_one();
            }
        });
        let mut state = queue.0.lock().unwrap();
        let initial = misses;
        let mut misses = misses;
        if !state.1 && !state.2 {
            let mut left = spin_allowance(2, misses);
            if left > 0 {
                state.0 = OwnerWait::Probing;
                queue.2.store(false, Ordering::Relaxed);
                drop(state);
                while left > 0 {
                    left = probe_again(left, false, queue.2.load(Ordering::Relaxed));
                }
                state = queue.0.lock().unwrap();
                state.0 = OwnerWait::Running;
            }
            let ready = recheck(&mut misses, state.1, state.2);
            if ready || initial >= 16383 {
                assert_eq!(misses, 0);
            } else {
                assert_eq!(misses, initial + 1);
            }
            if !ready {
                state.0 = OwnerWait::Parked;
                while !state.1 && !state.2 {
                    state = queue.1.wait(state).unwrap();
                }
                state.0 = OwnerWait::Running;
            }
        }
        assert_eq!((state.1, state.2), (root, !root));
        drop(state);
        publisher.join().unwrap();
    });
}
#[test]
fn root_announcement_and_park() {
    race(true, 0);
}
#[test]
fn task_announcement_and_park() {
    race(false, 0);
}
#[test]
fn backed_off_waiter_still_receives_the_signal() {
    race(true, 32);
    race(false, 16383);
}
