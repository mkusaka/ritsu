//! Publish to the root or local task while the owner probes, before it
//! starts probing, or after it commits to a blocking wait.
use loom::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
};
include!("../../src/hint_steps.rs");
include!("../../src/root_probe.rs");
macro_rules! run {
    ($($i:item)*) => { $($i)* };
}
hint_steps!(run);
root_probe!(run);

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
            drop(state);
            if notify {
                remote.1.notify_one();
            }
        });
        let mut state = queue.0.lock().unwrap();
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
            if !recheck(&mut misses, state.1, state.2) {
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
}
