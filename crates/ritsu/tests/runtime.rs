use ritsu::runtime::SpawnErrorKind;
use ritsu::{channel::oneshot, Cancelled, LocalExecutor, Runtime};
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
        Err(e) if e.kind() == SpawnErrorKind::InvalidWorker
    ));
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
    assert!(matches!(rt.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Full));
    task.abort();
    task.abort();
    assert_eq!(LocalExecutor::new().run_until(task), Err(Cancelled.into()));
    assert_eq!(rx.try_recv().unwrap(), id);
}

#[test]
fn shutdown_cancels_and_closes_all_submission_handles() {
    let rt = Runtime::new(2, 1).unwrap();
    let submit = rt.spawner();
    let task = rt.spawn(pending::<()>()).unwrap();
    rt.shutdown();
    assert!(matches!(submit.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Closed));
    assert_eq!(LocalExecutor::new().run_until(task), Err(Cancelled.into()));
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
    assert_eq!(
        ex.run_until(group.join_all()),
        [Err(Cancelled.into()), Err(Cancelled.into())]
    );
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
    let error = ex.run_until(task).unwrap_err();
    assert_eq!(error.into_panic().downcast_ref(), Some(&"child panic"));
    let next = rt.spawn(async { 42 }).unwrap();
    assert_eq!(ex.run_until(next), Ok(42));
}

#[test]
fn cancellation_before_claim_skips_user_poll() {
    let rt = Runtime::new(2, 2).unwrap();
    let s = rt.spawner();
    let ex = LocalExecutor::new();
    let (tx, rx) = mpsc::channel();
    let mut blockers = Vec::new();
    for _ in 0..2 {
        let (release, gate) = mpsc::channel();
        let signal = tx.clone();
        let task = s
            .spawn(async move {
                signal.send(()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
            })
            .unwrap();
        blockers.push((release, task));
        rx.recv_timeout(LIMIT).unwrap();
    }
    let task = s
        .spawn(async move {
            tx.send(()).unwrap();
        })
        .unwrap();
    task.abort();
    for (release, blocker) in blockers.into_iter().rev() {
        release.send(()).unwrap();
        ex.run_until(blocker).unwrap();
    }
    assert_eq!(ex.run_until(task), Err(Cancelled.into()));
    assert!(rx.try_recv().is_err());
}

#[test]
fn concurrent_submissions_survive_repeated_rescans() {
    submit_from_four_threads(false);
}

fn submit_from_four_threads(stays: bool) {
    let rt = if stays {
        Runtime::with_work_stealing(4, 64)
    } else {
        Runtime::new(4, 64)
    }
    .unwrap();
    let producers: Vec<_> = (0..4)
        .map(|producer| {
            let s = rt.spawner();
            thread::spawn(move || {
                let ex = LocalExecutor::new();
                for round in 0..16 {
                    let tasks: Vec<_> = (0..16)
                        .map(|index| {
                            s.spawn(async move {
                                let owner = thread::current().id();
                                let mut first = true;
                                poll_fn(|cx| {
                                    if std::mem::take(&mut first) {
                                        cx.waker().wake_by_ref();
                                        Poll::Pending
                                    } else {
                                        Poll::Ready(())
                                    }
                                })
                                .await;
                                assert!(!stays || thread::current().id() == owner);
                                (producer, round, index)
                            })
                            .unwrap()
                        })
                        .collect();
                    for (index, task) in tasks.into_iter().enumerate() {
                        assert_eq!(ex.run_until(task), Ok((producer, round, index)));
                    }
                }
            })
        })
        .collect();
    for producer in producers {
        producer.join().unwrap();
    }
}
