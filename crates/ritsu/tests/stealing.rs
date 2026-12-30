//! Contention, saturation and shutdown with and without work stealing.
#[path = "support/runtimes.rs"]
mod runtimes;
use ritsu::{runtime::SpawnErrorKind, Cancelled, LocalExecutor};
use runtimes::with_work_stealing as start;
use std::{
    future::{pending, poll_fn},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Barrier,
    },
    task::{Poll, Waker},
    thread::{self, ThreadId},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn capacity_is_exact_and_one_worker_starts_tasks_in_order() {
    let rt = runtimes::new(1, 17).unwrap();
    let ex = LocalExecutor::new();
    let pool = rt.spawner();
    let gate = Arc::new(Barrier::new(2));
    let other = gate.clone();
    let held = rt
        .spawn(async move {
            other.wait();
            other.wait();
        })
        .unwrap();
    gate.wait();
    let order = Arc::new(AtomicUsize::new(0));
    let mut jobs = rt.group();
    for _ in 1..17 {
        let counter = order.clone();
        jobs.spawn(async move { counter.fetch_add(1, Ordering::Relaxed) })
            .unwrap();
    }
    assert!(rt.spawn(async {}).unwrap_err().is_full());
    gate.wait();
    ex.run_until(held).unwrap();
    let results = ex.run_until(jobs.join_all());
    assert_eq!(results, (0..16).map(Ok).collect::<Vec<_>>());
    let pending: Vec<_> = (0..17)
        .map(|_| pool.spawn(pending::<()>()).unwrap())
        .collect();
    assert!(rt.spawn(async {}).unwrap_err().is_full());
    rt.shutdown();
    for job in pending {
        assert_eq!(ex.run_until(job), Err(Cancelled.into()));
    }
    assert!(matches!(pool.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Closed));
}

struct Probe(Arc<AtomicUsize>);
impl Drop for Probe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn racing_submit_and_close_destroy_every_payload_once() {
    race_close(false);
}

fn race_close(steal: bool) {
    for capacity in [9, 200] {
        let build = if steal { start } else { runtimes::new };
        let rt = build(3, capacity).unwrap();
        let drops = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Barrier::new(5));
        let n = if cfg!(miri) { 4 } else { 512 };
        thread::scope(|scope| {
            for _ in 0..4 {
                let gate = gate.clone();
                let pool = rt.spawner();
                let count = drops.clone();
                scope.spawn(move || {
                    let mut accepted = Vec::new();
                    for i in 0..n {
                        if i == n / 2 {
                            gate.wait();
                        }
                        let marker = Probe(count.clone());
                        let body = async move {
                            pending::<()>().await;
                            drop(marker);
                        };
                        let task = if steal {
                            pool.spawn_preferred(0, body)
                        } else {
                            pool.spawn(body)
                        };
                        if let Ok(job) = task {
                            if i % 2 == 0 {
                                job.abort();
                            }
                            accepted.push(job);
                        }
                    }
                    let ex = LocalExecutor::new();
                    for job in accepted {
                        assert_eq!(ex.run_until(job), Err(Cancelled.into()));
                    }
                });
            }
            gate.wait();
            rt.shutdown();
        });
        assert_eq!(drops.load(Ordering::Relaxed), 4 * n);
    }
}

#[test]
fn concurrent_producers_reuse_capacity_under_contention() {
    let rt = runtimes::new(4, 15).unwrap();
    let n = if cfg!(miri) { 2 } else { 64 };
    thread::scope(|scope| {
        for producer in 0..4 {
            let pool = rt.spawner();
            scope.spawn(move || {
                let ex = LocalExecutor::new();
                for round in 0..n {
                    let mut jobs = Vec::new();
                    for id in 0..24 {
                        match pool.spawn(async move { (producer, round, id) }) {
                            Ok(job) => jobs.push((id, job)),
                            Err(e) if e.kind() == SpawnErrorKind::Full => (),
                            Err(e) => panic!("{e:?}"),
                        }
                    }
                    for (id, job) in jobs {
                        assert_eq!(ex.run_until(job), Ok((producer, round, id)));
                    }
                }
            });
        }
    });
    rt.shutdown();
}

#[test]
fn six_hot_peers_do_not_starve_a_new_task_or_revive_retired_wakers() {
    let rt = runtimes::new(1, 7).unwrap();
    let ex = LocalExecutor::new();
    let (start, ready) = mpsc::channel();
    let timeout = Duration::from_secs(5);
    let mut peers = Vec::new();
    for _ in 0..6 {
        let mut once = Some(start.clone());
        peers.push(
            rt.spawn(poll_fn(move |cx| {
                if let Some(start) = once.take() {
                    start.send(()).unwrap();
                }
                cx.waker().wake_by_ref();
                Poll::<()>::Pending
            }))
            .unwrap(),
        );
    }
    for _ in 0..6 {
        ready.recv_timeout(timeout).unwrap();
    }
    let mut stale: Option<Waker> = None;
    for generation in 0..if cfg!(miri) { 4 } else { 64 } {
        let (signal, started) = mpsc::channel();
        let (unlock, gate) = mpsc::channel();
        let mut initial = true;
        let task = rt
            .spawn(poll_fn(move |cx| {
                if std::mem::take(&mut initial) {
                    signal.send(cx.waker().clone()).unwrap();
                    gate.recv_timeout(timeout).unwrap();
                    Poll::Pending
                } else {
                    // This wake can outlive the task.
                    cx.waker().wake_by_ref();
                    Poll::Ready(generation)
                }
            }))
            .unwrap();
        let wake = started.recv_timeout(timeout).unwrap();
        if let Some(previous) = stale.replace(wake.clone()) {
            previous.wake();
        }
        match generation % 4 {
            0 => {
                // No external notification. The captured abort
                // callback alone must wake the worker.
                task.abort();
                task.abort();
            }
            2 => {
                // Force the abort callback to coalesce with a
                // published wake while the first poll is blocked.
                wake.wake();
                task.abort();
            }
            _ => {
                wake.wake_by_ref();
                wake.wake();
            }
        }
        unlock.send(()).unwrap();
        assert_eq!(
            ex.run_until(task),
            if generation % 2 == 0 {
                Err(Cancelled.into())
            } else {
                Ok(generation)
            }
        );
    }
    rt.shutdown();
    stale.unwrap().wake();
    for peer in peers {
        assert_eq!(ex.run_until(peer), Err(Cancelled.into()));
    }
}

#[test]
fn a_final_wake_does_not_keep_a_full_worker_busy() {
    let ex = LocalExecutor::new();
    let rt = runtimes::new(1, 1).unwrap();
    for i in 0..256 {
        let job = rt
            .spawn(poll_fn(move |cx| {
                // This wake can still be queued when the slot is reused.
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
fn racing_wakes_resume_a_task_once_and_later_ones_do_nothing() {
    let rt = runtimes::new(2, 2).unwrap();
    let pool = rt.spawner();
    let ex = LocalExecutor::new();
    let (wakes, wake_rx) = mpsc::channel();
    let (released, dropped) = mpsc::channel();
    let guard = Report(released);
    let mut polls = 0;
    let task = pool
        .spawn(poll_fn(move |cx| {
            let _keep = &guard;
            polls += 1;
            if polls == 1 {
                wakes.send(cx.waker().clone()).unwrap();
                return Poll::Pending;
            }
            Poll::Ready(polls)
        }))
        .unwrap();
    let wake = wake_rx.recv_timeout(LIMIT).unwrap();
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| wake.wake_by_ref());
        }
    });
    assert_eq!(ex.run_until(task), Ok(2));
    let place = dropped.recv_timeout(LIMIT).unwrap();
    assert_ne!(place, thread::current().id());
    rt.shutdown();
    wake.wake();
    assert!(dropped.try_recv().is_err());
    assert!(matches!(pool.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Closed));
}

struct Report(mpsc::Sender<ThreadId>);
impl Drop for Report {
    fn drop(&mut self) {
        let _ = self.0.send(thread::current().id());
    }
}

#[test]
fn a_full_group_returns_results_in_submission_order() {
    full_group(runtimes::new(4, 64).unwrap());
}

fn full_group(rt: ritsu::Runtime) {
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
