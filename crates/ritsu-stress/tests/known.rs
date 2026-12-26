//! Issues from the usability backlog in docs/plan.md that no other suite
//! covers. Each test describes the wanted behavior and fails today. Remove
//! the attribute together with the backlog row.

use ritsu::{
    channel, io,
    primitives::{Notify, Semaphore},
    sync::Mutex,
    LocalExecutor,
};
use ritsu_stress::Probe;
use std::{
    future::Future,
    time::{Duration, Instant},
};

/// A loop that never waits must still let a surrounding timeout fire. The
/// loop ends by itself after a while, so that a failure is not a hang.
fn yields(step: impl AsyncFn()) {
    let begin = Instant::now();
    let endless = async {
        while begin.elapsed() < Duration::from_secs(2) {
            step().await;
        }
    };
    let result = LocalExecutor::new().run_until(io::timeout(Duration::from_millis(5), endless));
    assert!(result.is_err(), "the loop never yielded");
}

#[test]
#[ignore = "known: docs/plan.md, usability backlog, Budget"]
fn uncontended_lock_yields() {
    let lock = Mutex::new(());
    yields(async || drop(lock.lock().await));
}

#[test]
#[ignore = "known: docs/plan.md, usability backlog, Budget"]
fn uncontended_permit_yields() {
    let pool = Semaphore::new(1);
    yields(async || drop(pool.acquire().await));
}

#[test]
#[ignore = "known: docs/plan.md, usability backlog, Budget"]
fn stored_signal_yields() {
    let signal = Notify::new();
    yields(async || {
        signal.notify_one();
        signal.notified().await;
    });
}

#[test]
#[ignore = "known: docs/plan.md, usability backlog, Budget"]
fn ready_oneshot_yields() {
    yields(async || {
        let (tx, rx) = ritsu::oneshot::channel();
        tx.send(()).unwrap();
        rx.await.unwrap();
    });
}

/// The waiting sender loses every race against new senders.
#[test]
#[ignore = "known: docs/plan.md, usability backlog, Channels"]
fn waiting_sender_is_not_starved() {
    let (tx, rx) = channel::bounded(1);
    tx.try_send(0).unwrap();
    let mut waiting = Probe::new(tx.send(1));
    assert!(waiting.poll(false).is_pending());
    for _ in 0..1000 {
        rx.try_recv().unwrap();
        // Another sender is faster than the woken one.
        let _ = tx.try_send(0);
        if waiting.woken() && waiting.poll(false).is_ready() {
            return;
        }
    }
    panic!("starved for 1000 rounds");
}

#[test]
#[ignore = "known: docs/plan.md, usability backlog, Locks"]
fn finished_lock_panics_when_polled_again() {
    let lock = Mutex::new(());
    let mut future = Box::pin(lock.lock());
    let mut poll = || {
        let waker = std::task::Waker::noop();
        let mut context = std::task::Context::from_waker(waker);
        future.as_mut().poll(&mut context).is_ready()
    };
    assert!(poll());
    let again = std::panic::catch_unwind(std::panic::AssertUnwindSafe(poll));
    assert!(again.is_err(), "a finished lock was polled again");
}

#[test]
#[ignore = "known: docs/plan.md, usability backlog, Broadcast"]
fn read_broadcast_values_are_released() {
    let ledger = ritsu_stress::Ledger::new();
    let (tx, mut rx) = channel::broadcast::channel(4);
    assert!(tx.send(ledger.token()).is_ok());
    drop(rx.try_recv());
    assert!(ledger.dropped(0), "the value outlives its last read");
}
