use ritsu::LocalExecutor;
use std::{
    future::poll_fn,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    task::{Poll, Waker},
    thread,
};

#[test]
fn remote_root_and_children_survive_repeated_idle_transitions() {
    for budget in [0, 1, 128] {
        let executor = LocalExecutor::new();
        let completed = Arc::new(AtomicBool::new(false));
        thread::scope(|scope| {
            let (tx, rx) = mpsc::channel::<Waker>();
            let flag = completed.clone();
            let remote = scope.spawn(move || {
                while let Ok(wake) = rx.recv() {
                    flag.store(true, Ordering::Release);
                    wake.wake();
                }
            });
            for child in [false, true] {
                let request = tx.clone();
                let flag = completed.clone();
                let mut waiting = false;
                let mut pending = 0;
                let future = poll_fn(move |cx| {
                    if waiting && !flag.swap(false, Ordering::AcqRel) {
                        return Poll::Pending;
                    }
                    if pending == 48 {
                        return Poll::Ready(pending);
                    }
                    waiting = true;
                    pending += 1;
                    request.send(cx.waker().clone()).unwrap();
                    Poll::Pending
                });
                if child {
                    let task = executor.spawn_local(future);
                    assert_eq!(executor.run_until_with_spin_budget(task, budget), Ok(48));
                } else {
                    assert_eq!(executor.run_until_with_spin_budget(future, budget), 48);
                }
            }
            drop(tx);
            remote.join().unwrap();
        });
    }
}
