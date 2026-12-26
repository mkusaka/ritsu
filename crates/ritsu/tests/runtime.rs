use ritsu::runtime::SpawnError;
use ritsu::{oneshot, Cancelled, LocalExecutor, Runtime};
use std::future::{pending, poll_fn};
use std::sync::mpsc;
use std::task::Poll;
use std::thread;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn rejects_bad_configuration_and_addresses() {
    assert!(Runtime::new(0, 1).is_err());
    assert!(Runtime::new(1, 0).is_err());
    let rt = Runtime::new(1, 1).unwrap();
    assert!(matches!(
        rt.spawner().spawn_on(1, async {}),
        Err(SpawnError::InvalidWorker)
    ));
}

#[test]
fn saturated_owner_accepts_notifications_and_reuses_capacity() {
    let rt = Runtime::new(2, 1).unwrap();
    let ex = LocalExecutor::new();
    let submit = rt.spawner();
    let (tx, rx) = oneshot::channel();
    let (started, owner) = mpsc::channel();
    let first = submit
        .spawn_on(0, async move {
            started.send(thread::current().id()).unwrap();
            let value = rx.await.unwrap();
            (thread::current().id(), value)
        })
        .unwrap();
    let id = owner.recv_timeout(LIMIT).unwrap();
    assert!(matches!(
        submit.spawn_on(0, async {}),
        Err(SpawnError::Full)
    ));
    let second = rt.spawn(async { thread::current().id() }).unwrap();
    assert_ne!(ex.run_until(second).unwrap(), id);
    thread::spawn(move || tx.send(42).unwrap()).join().unwrap();
    assert_eq!(ex.run_until(first), Ok((id, 42)));
    let next = submit
        .spawn_on(0, async { thread::current().id() })
        .unwrap();
    assert_eq!(ex.run_until(next), Ok(id));
}

struct ReportDrop(mpsc::Sender<thread::ThreadId>);

impl Drop for ReportDrop {
    fn drop(&mut self) {
        let _ = self.0.send(thread::current().id());
    }
}

#[test]
fn abort_idle_task_drops_payload_on_owner_even_when_full() {
    let rt = Runtime::new(1, 1).unwrap();
    let (tx, rx) = mpsc::channel();
    let guard = ReportDrop(tx.clone());
    let task = rt
        .spawn(async move {
            tx.send(thread::current().id()).unwrap();
            pending::<()>().await;
            drop(guard);
        })
        .unwrap();
    let id = rx.recv_timeout(LIMIT).unwrap();
    assert!(matches!(rt.spawn(async {}), Err(SpawnError::Full)));
    task.abort();
    task.abort();
    assert_eq!(LocalExecutor::new().run_until(task), Err(Cancelled));
    assert_eq!(rx.try_recv().unwrap(), id);
}

#[test]
fn shutdown_cancels_and_closes_all_submission_handles() {
    let rt = Runtime::new(2, 1).unwrap();
    let submit = rt.spawner();
    let task = rt.spawn(pending::<()>()).unwrap();
    rt.shutdown();
    assert!(matches!(submit.spawn(async {}), Err(SpawnError::Closed)));
    assert_eq!(LocalExecutor::new().run_until(task), Err(Cancelled));
}

#[test]
fn group_joins_in_submission_order_and_aborts_remaining_children() {
    let rt = Runtime::new(2, 4).unwrap();
    let ex = LocalExecutor::new();
    let mut group = rt.group();
    for i in 0..8 {
        group.spawn(async move { i }).unwrap();
    }
    assert_eq!(
        ex.run_until(group.join_all()),
        (0..8).map(Ok).collect::<Vec<_>>()
    );
    let mut group = rt.group();
    group.spawn(pending::<()>()).unwrap();
    group.spawn(pending::<()>()).unwrap();
    group.abort_all();
    assert_eq!(ex.run_until(group.join_all()), vec![Err(Cancelled); 2]);
}

#[test]
fn group_drop_reclaims_pending_child() {
    let rt = Runtime::new(1, 1).unwrap();
    let mut group = rt.group();
    let (tx, rx) = mpsc::channel();
    let guard = ReportDrop(tx);
    group
        .spawn(async move {
            pending::<()>().await;
            drop(guard);
        })
        .unwrap();
    drop(group);
    assert_ne!(rx.recv_timeout(LIMIT).unwrap(), thread::current().id());
}

#[test]
fn repeated_external_submission_and_wake_during_poll() {
    let rt = Runtime::new(2, 1).unwrap();
    let submit = rt.spawner();
    thread::spawn(move || {
        let ex = LocalExecutor::new();
        for n in 0..128 {
            let mut first = true;
            let task = submit
                .spawn(poll_fn(move |cx| {
                    if std::mem::take(&mut first) {
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    } else {
                        Poll::Ready(n)
                    }
                }))
                .unwrap();
            assert_eq!(ex.run_until(task), Ok(n));
        }
    })
    .join()
    .unwrap();
}

#[test]
fn panicking_poll_does_not_retire_worker() {
    let rt = Runtime::new(1, 1).unwrap();
    let ex = LocalExecutor::new();
    let task = rt.spawn(async { panic!("child panic") }).unwrap();
    assert_eq!(ex.run_until(task), Err(Cancelled));
    let next = rt.spawn(async { 42 }).unwrap();
    assert_eq!(ex.run_until(next), Ok(42));
}
