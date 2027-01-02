use ritsu::runtime::SpawnErrorKind;
use ritsu::{channel::oneshot, Cancelled, LocalExecutor, Runtime};
use std::future::{pending, poll_fn, Future};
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

#[test]
fn a_full_runtime_services_a_remote_wake_and_readmits_work() {
    let rt = Runtime::new(2, 1).unwrap();
    let (send, mut receive) = oneshot::channel();
    let (started, wait) = mpsc::channel();
    let mut started = Some(started);
    let first = rt
        .spawn(poll_fn(move |cx| {
            let poll = std::pin::Pin::new(&mut receive).poll(cx);
            if let Some(started) = started.take() {
                assert!(poll.is_pending());
                started.send(()).unwrap();
            }
            poll.map(Result::unwrap)
        }))
        .unwrap();
    wait.recv_timeout(LIMIT).unwrap();
    let other = rt.spawn(pending::<()>()).unwrap();
    assert!(rt.spawn(async {}).unwrap_err().is_full());

    rt.block_on(ritsu::time::timeout(LIMIT, async {
        let mut next = std::pin::pin!(rt.spawn_wait(async { 7 }));
        poll_fn(|cx| {
            assert!(next.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        thread::spawn(move || send.send(42).unwrap())
            .join()
            .unwrap();
        assert_eq!(first.await, Ok(42));
        assert_eq!(next.await.unwrap().await, Ok(7));
    }))
    .unwrap();
    drop(other);
}

#[test]
fn outside_submission_advances_the_home_cursor_once() {
    let runtime = Runtime::new(2, 2).unwrap();
    let spawner = runtime.spawner();
    let live: Vec<_> = (0..4)
        .map(|_| spawner.spawn(pending::<()>()).unwrap())
        .collect();
    assert_eq!(
        [spawner.outstanding_on(0), spawner.outstanding_on(1)],
        [Some(2), Some(2)]
    );
    drop(live);
}

#[test]
fn another_worker_runs_work_queued_by_a_blocked_poll() {
    let rt = Runtime::new(2, 2).unwrap();
    let (ran, done) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let parent = rt
        .spawn(async move {
            let owner = thread::current().id();
            let child = ritsu::runtime::Spawner::current()
                .unwrap()
                .spawn(async move { ran.send((owner, thread::current().id())).unwrap() })
                .unwrap();
            blocked.recv_timeout(LIMIT).unwrap();
            child.await.unwrap();
        })
        .unwrap();
    let result = done.recv_timeout(LIMIT);
    release.send(()).unwrap();
    let (owner, helper) = result.unwrap();
    assert_ne!(owner, helper);
    assert_eq!(rt.block_on(parent), Ok(()));
}

/// Present core only: a worker has a capacity of its own.
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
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
        Err(e) if e.kind() == SpawnErrorKind::Full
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

/// Present core only: a task can be tied to a worker, which has a capacity of its own.
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn blocked_worker_loses_only_movable_jobs_and_regains_capacity() {
    let rt = Runtime::with_work_stealing(2, 2).unwrap();
    let s = rt.spawner();
    let ex = LocalExecutor::new();
    let (start, started) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let blocker = s
        .spawn_on(0, async move {
            start.send(thread::current().id()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
        })
        .unwrap();
    let owner = started.recv_timeout(LIMIT).unwrap();
    let (tx, rx) = mpsc::channel();
    let guard = ReportDrop(tx.clone());
    let stolen = s
        .spawn_preferred(0, async move {
            tx.send(thread::current().id()).unwrap();
            pending::<()>().await;
            drop(guard);
        })
        .unwrap();
    let thief = rx.recv_timeout(LIMIT).unwrap();
    assert_ne!(owner, thief);
    let fixed = s.spawn_on(0, async { thread::current().id() }).unwrap();
    let other = s.spawn_on(1, pending::<()>()).unwrap();
    assert!(matches!(s.spawn_on(1, async {}), Err(e) if e.kind() == SpawnErrorKind::Full));
    stolen.abort();
    assert_eq!(ex.run_until(stolen), Err(Cancelled.into()));
    assert_eq!(rx.try_recv().unwrap(), thief);
    let check = s.spawn_on(1, async { thread::current().id() }).unwrap();
    assert_eq!(ex.run_until(check), Ok(thief));
    release.send(()).unwrap();
    ex.run_until(blocker).unwrap();
    assert_eq!(ex.run_until(fixed), Ok(owner));
    rt.shutdown();
    assert_eq!(ex.run_until(other), Err(Cancelled.into()));
}

#[test]
fn free_worker_polls_while_peer_is_blocked_and_shutdown_cleans_up() {
    let rt = Runtime::with_work_stealing(2, 2).unwrap();
    let s = rt.spawner();
    let ex = LocalExecutor::new();
    let (start, started) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let blocker = s
        .spawn_on(0, async move {
            start.send(thread::current().id()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
        })
        .unwrap();
    let owner = started.recv_timeout(LIMIT).unwrap();
    let first = s.spawn_on(1, pending::<()>()).unwrap();
    let second = s.spawn_on(1, pending::<()>()).unwrap();
    let (tx, rx) = mpsc::channel();
    let guard = ReportDrop(tx.clone());
    let stolen = s
        .spawn_preferred(0, async move {
            tx.send(thread::current().id()).unwrap();
            pending::<()>().await;
            drop(guard);
        })
        .unwrap();
    first.abort();
    assert_eq!(ex.run_until(first), Err(Cancelled.into()));
    let thief = rx.recv_timeout(LIMIT).unwrap();
    assert_ne!(owner, thief);
    release.send(()).unwrap();
    ex.run_until(blocker).unwrap();
    rt.shutdown();
    let dropped_by = rx.try_recv().unwrap();
    assert!(dropped_by == owner || dropped_by == thief);
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert_eq!(ex.run_until(stolen), Err(Cancelled.into()));
    assert_eq!(ex.run_until(second), Err(Cancelled.into()));
    assert!(matches!(
        s.spawn_preferred(0, async {}),
        Err(e) if e.kind() == SpawnErrorKind::Closed
    ));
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

/// Present core only: a task that has started stays on its worker.
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn concurrent_movable_submissions_stay_where_they_start() {
    submit_from_four_threads(true);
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

/// Present core only: every thief must find work queued at the same source.
#[test]
fn concentrated_work_recruits_every_available_peer() {
    let rt = Runtime::with_work_stealing(4, 4).unwrap();
    let submit = rt.spawner();
    let (tx, rx) = mpsc::channel();
    let mut jobs = Vec::new();
    // Keep the source and each successful thief blocked until all have
    // started. Each additional submission must find another eligible peer.
    for i in 0..4 {
        let (release, gate) = mpsc::channel();
        let ready = tx.clone();
        let job = async move {
            ready.send(thread::current().id()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
        };
        let task = if i == 0 {
            submit.spawn_on(0, job)
        } else {
            submit.spawn_preferred(0, job)
        }
        .unwrap();
        let id = rx.recv_timeout(LIMIT).unwrap();
        jobs.push((release, task, id));
    }
    let ids: std::collections::HashSet<_> = jobs.iter().map(|j| j.2).collect();
    assert_eq!(ids.len(), 4);
    for (release, task, _) in jobs {
        release.send(()).unwrap();
        LocalExecutor::new().run_until(task).unwrap();
    }
}
