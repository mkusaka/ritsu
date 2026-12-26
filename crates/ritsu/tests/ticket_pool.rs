#![cfg(target_has_atomic = "64")]

#[path = "support/backends.rs"]
mod backends;
use ritsu::{runtime::SpawnErrorKind, Cancelled, LocalExecutor};
use std::{
    future::{pending, poll_fn},
    sync::mpsc,
    task::Poll,
    thread::{self, ThreadId},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn stolen_task_resumes_and_drops_on_the_thief() {
    for start in [backends::ticket, backends::atomic] {
        let rt = start(2, 2).unwrap();
        let pool = rt.spawner();
        let ex = LocalExecutor::new();
        let (home_tx, home_rx) = mpsc::channel();
        let (unlock, locked) = mpsc::channel();
        let held = pool
            .spawn_on(0, async move {
                home_tx.send(thread::current().id()).unwrap();
                locked.recv_timeout(LIMIT).unwrap();
            })
            .unwrap();
        let home = home_rx.recv_timeout(LIMIT).unwrap();
        let (wakes, wake_rx) = mpsc::channel();
        let (released, dropped) = mpsc::channel();
        let guard = Report(released);
        let mut first = true;
        let task = pool
            .spawn_preferred(
                0,
                poll_fn(move |cx| {
                    let _keep = &guard;
                    if std::mem::take(&mut first) {
                        wakes
                            .send((thread::current().id(), cx.waker().clone()))
                            .unwrap();
                        Poll::Pending
                    } else {
                        Poll::Ready(thread::current().id())
                    }
                }),
            )
            .unwrap();
        let (thief, wake) = wake_rx.recv_timeout(LIMIT).unwrap();
        assert_ne!(home, thief);
        let pinned = pool.spawn_on(0, async { thread::current().id() }).unwrap();
        let fixed = pool.spawn_on(1, pending::<()>()).unwrap();
        assert!(matches!(pool.spawn_on(1, async {}), Err(e) if e.kind() == SpawnErrorKind::Full));
        unlock.send(()).unwrap();
        ex.run_until(held).unwrap();
        assert_eq!(ex.run_until(pinned), Ok(home));
        // The home worker is idle again and cannot steal this task back.
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| wake.wake_by_ref());
            }
        });
        assert_eq!(ex.run_until(task), Ok(thief));
        assert_eq!(dropped.recv_timeout(LIMIT).unwrap(), thief);
        rt.shutdown();
        assert_eq!(ex.run_until(fixed), Err(Cancelled.into()));
        wake.wake();
        assert!(matches!(pool.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Closed));
    }
}

struct Report(mpsc::Sender<ThreadId>);
impl Drop for Report {
    fn drop(&mut self) {
        let _ = self.0.send(thread::current().id());
    }
}

#[test]
fn stale_ticket_drain_restarts_full_worker_admission() {
    let ex = LocalExecutor::new();
    let rt = backends::ticket(1, 1).unwrap();
    for i in 0..256 {
        let job = rt
            .spawn(poll_fn(move |cx| {
                // A final wake before completion must be drained before slot reuse.
                cx.waker().wake_by_ref();
                Poll::Ready(i)
            }))
            .unwrap();
        assert_eq!(ex.run_until(job), Ok(i));
    }
    let failed = rt.spawn(async { panic!("poll failure") }).unwrap();
    assert!(ex.run_until(failed).unwrap_err().is_panic());
    assert_eq!(ex.run_until(rt.spawn(async { 7 }).unwrap()), Ok(7));
}

#[test]
fn saturated_thief_retries_after_abort_and_shutdown_releases_payloads() {
    for start in [backends::ticket, backends::atomic] {
        let rt = start(2, 2).unwrap();
        let ex = LocalExecutor::new();
        let pool = rt.spawner();
        let (unlock, gate) = mpsc::channel();
        let (owners, observed) = mpsc::channel();
        let blocker = pool
            .spawn_on(0, async move {
                owners.send(thread::current().id()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
            })
            .unwrap();
        let home = observed.recv_timeout(LIMIT).unwrap();
        let first = pool.spawn_on(1, pending::<()>()).unwrap();
        let second = pool.spawn_on(1, pending::<()>()).unwrap();
        let (started, owner) = mpsc::channel();
        let (released, dropped) = mpsc::channel();
        let guard = Report(released);
        let movable = pool
            .spawn_preferred(0, async move {
                started.send(thread::current().id()).unwrap();
                pending::<()>().await;
                drop(guard);
            })
            .unwrap();
        first.abort();
        assert_eq!(ex.run_until(first), Err(Cancelled.into()));
        let thief = owner.recv_timeout(LIMIT).unwrap();
        assert_ne!(home, thief);
        unlock.send(()).unwrap();
        ex.run_until(blocker).unwrap();
        rt.shutdown();
        assert_eq!(dropped.recv_timeout(LIMIT).unwrap(), thief);
        assert_eq!(ex.run_until(movable), Err(Cancelled.into()));
        assert_eq!(ex.run_until(second), Err(Cancelled.into()));
    }
}

#[test]
fn groups_cross_many_shards_and_preserve_submission_order() {
    assert!(backends::ticket(0, 1).is_err());
    assert!(backends::ticket(1, 0).is_err());
    let rt = backends::ticket(4, 64).unwrap();
    let ex = LocalExecutor::new();
    let mut jobs = rt.group();
    let (ready, wakes) = mpsc::channel();
    for id in 0..256 {
        let mut publisher = Some(ready.clone());
        // A job stolen while spawn visits the workers can hide the last free
        // slot, so an exact fill has to wait instead of failing on Full.
        ex.run_until(jobs.spawn_wait(poll_fn(move |cx| {
            if let Some(sender) = publisher.take() {
                sender.send(cx.waker().clone()).unwrap();
                Poll::Pending
            } else {
                Poll::Ready(id)
            }
        })))
        .unwrap();
    }
    let all: Vec<_> = (0..256)
        .map(|_| wakes.recv_timeout(LIMIT).unwrap())
        .collect();
    assert!(matches!(rt.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Full));
    for wake in all.into_iter().rev() {
        wake.wake();
    }
    assert_eq!(
        ex.run_until(jobs.join_all()),
        (0..256).map(Ok).collect::<Vec<_>>()
    );
}
