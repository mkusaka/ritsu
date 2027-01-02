//! Every order of sleeping and waking in a small runtime, with weak memory. The
//! watcher is off, and Loom has no time, so a lost wake is a deadlock.
#![cfg(not(miri))]
use loom::{sync::Mutex, thread};
use ritsu_core_loom::{
    runtime::{block_on, Builder},
    task::JoinError,
};
use std::{
    future::poll_fn,
    sync::Arc,
    task::{Poll, Waker},
};

fn model(preemptions: usize, test: impl Fn() + Send + Sync + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(preemptions);
    builder.max_branches = 20_000;
    builder.check(test);
}

#[test]
fn a_task_from_outside_wakes_a_worker() {
    // Two workers and two preemptions take minutes.
    for (workers, preemptions) in [(1, 3), (2, 1)] {
        model(preemptions, move || {
            let runtime = Builder::new(workers).watch(None).build().unwrap();
            assert_eq!(block_on(runtime.spawn(async { 3 })).unwrap(), 3);
        });
    }
}

#[test]
fn a_wake_reaches_a_task_whose_worker_goes_to_sleep() {
    model(2, || {
        let runtime = Builder::new(1).watch(None).build().unwrap();
        // The lock belongs to Loom, because it orders the flag and the waker.
        let slot: Arc<Mutex<(bool, Option<Waker>)>> = Arc::new(Mutex::new((false, None)));
        let place = slot.clone();
        let task = runtime.spawn(poll_fn(move |context| {
            let mut state = place.lock().unwrap();
            if state.0 {
                return Poll::Ready(());
            }
            state.1 = Some(context.waker().clone());
            Poll::Pending
        }));
        let waker = {
            let mut state = slot.lock().unwrap();
            state.0 = true;
            state.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        block_on(task).unwrap();
    });
}

#[test]
fn shutdown_races_the_first_park() {
    model(1, || {
        let runtime = Builder::new(1).watch(None).build().unwrap();
        let old = runtime.spawner();
        drop(runtime);
        assert_eq!(block_on(old.spawn(async {})), Err(JoinError::Closed));
    });
}

#[test]
fn the_end_races_with_a_spawn() {
    model(2, || {
        let runtime = Builder::new(1).watch(None).build().unwrap();
        let spawner = runtime.spawner();
        let other = thread::spawn(move || spawner.spawn(std::future::pending::<()>()));
        drop(runtime);
        let task = other.join().unwrap();
        let end = block_on(task).unwrap_err();
        assert!(matches!(end, JoinError::Cancelled | JoinError::Closed));
    });
}
