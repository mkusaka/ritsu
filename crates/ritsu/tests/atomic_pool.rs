#![cfg(target_has_atomic = "64")]
use ritsu::{runtime::SpawnErrorKind, Cancelled, LocalExecutor, Runtime};
use std::{
    future::pending,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier,
    },
    thread,
};

#[test]
fn partial_final_lane_preserves_capacity_and_owner_order() {
    for start in [
        Runtime::with_atomic_stealing,
        Runtime::with_atomic_slots,
        Runtime::with_embedded_wakes,
    ] {
        assert!(start(0, 3).is_err());
        assert!(start(2, 0).is_err());
        let rt = start(1, 17).unwrap();
        let ex = LocalExecutor::new();
        let pool = rt.spawner();
        assert!(matches!(
            pool.spawn_on(1, async {}),
            Err(e) if e.kind() == SpawnErrorKind::InvalidWorker
        ));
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
        for i in 1..17 {
            let counter = order.clone();
            jobs.spawn(async move { (i, counter.fetch_add(1, Ordering::Relaxed)) })
                .unwrap();
        }
        assert!(matches!(rt.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Full));
        gate.wait();
        ex.run_until(held).unwrap();
        let results: Vec<_> = ex
            .run_until(jobs.join_all())
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert_eq!(results.len(), 16);
        for (index, (submitted, _)) in results.iter().enumerate() {
            assert_eq!(*submitted, index + 1);
            if index > 0 && submitted % 7 != 0 {
                assert!(results[index - 1].1 < results[index].1);
            }
        }
        let pending: Vec<_> = (0..17)
            .map(|_| pool.spawn_on(0, pending::<()>()).unwrap())
            .collect();
        rt.shutdown();
        for job in pending {
            assert_eq!(ex.run_until(job), Err(Cancelled.into()));
        }
        assert!(matches!(pool.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Closed));
    }
}

struct Probe(Arc<AtomicUsize>);
impl Drop for Probe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn racing_submit_close_and_steal_destroy_every_payload_once() {
    for start in [
        Runtime::with_atomic_stealing,
        Runtime::with_atomic_slots,
        Runtime::with_embedded_wakes,
    ] {
        let rt = start(3, 9).unwrap();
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
                        if let Ok(job) = pool.spawn_preferred(0, async move {
                            pending::<()>().await;
                            drop(marker);
                        }) {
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
fn concurrent_producers_reuse_every_lane_under_contention() {
    for start in [
        Runtime::with_atomic_stealing,
        Runtime::with_atomic_slots,
        Runtime::with_embedded_wakes,
    ] {
        let rt = start(4, 15).unwrap();
        let n = if cfg!(miri) { 2 } else { 64 };
        thread::scope(|scope| {
            for worker in 0..4 {
                let pool = rt.spawner();
                scope.spawn(move || {
                    let ex = LocalExecutor::new();
                    for round in 0..n {
                        let mut jobs = Vec::new();
                        for id in 0..24 {
                            match pool.spawn_preferred(worker, async move { (worker, round, id) }) {
                                Ok(job) => jobs.push((id, job)),
                                Err(e) if e.kind() == SpawnErrorKind::Full => (),
                                Err(e) => panic!("{e:?}"),
                            }
                        }
                        for (id, job) in jobs {
                            assert_eq!(ex.run_until(job), Ok((worker, round, id)));
                        }
                    }
                });
            }
        });
        rt.shutdown();
    }
}

#[test]
fn six_hot_peers_do_not_starve_reused_slot_or_revive_retired_wakers() {
    for start in [
        Runtime::with_atomic_stealing,
        Runtime::with_atomic_slots,
        Runtime::with_embedded_wakes,
    ] {
        use std::{
            future::poll_fn,
            sync::mpsc,
            task::{Poll, Waker},
            time::Duration,
        };
        let rt = start(1, 7).unwrap();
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
                        // Leave a final stale byte that must drain before reuse.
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
                    // callback alone must publish the next ticket.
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
}

#[test]
fn movable_publication_skips_a_saturated_thief() {
    for start in [
        Runtime::with_atomic_stealing,
        Runtime::with_atomic_slots,
        Runtime::with_embedded_wakes,
    ] {
        use std::{sync::mpsc, time::Duration};
        let rt = start(3, 2).unwrap();
        let pool = rt.spawner();
        let ex = LocalExecutor::new();
        let (started, ready) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        let blocked = started.clone();
        let home = pool
            .spawn_on(0, async move {
                blocked.send(thread::current().id()).unwrap();
                gate.recv_timeout(timeout).unwrap();
            })
            .unwrap();
        let first = ready.recv_timeout(timeout).unwrap();
        let mut saturated = Vec::new();
        for _ in 0..2 {
            let hello = started.clone();
            saturated.push(
                pool.spawn_on(1, async move {
                    hello.send(thread::current().id()).unwrap();
                    pending::<()>().await;
                })
                .unwrap(),
            );
        }
        let full = ready.recv_timeout(timeout).unwrap();
        assert_eq!(full, ready.recv_timeout(timeout).unwrap());
        for _ in 0..if cfg!(miri) { 3 } else { 32 } {
            let hello = started.clone();
            let job = pool
                .spawn_preferred(0, async move {
                    hello.send(thread::current().id()).unwrap();
                })
                .unwrap();
            let thief = ready.recv_timeout(timeout).unwrap();
            assert_ne!(first, thief);
            assert_ne!(full, thief);
            ex.run_until(job).unwrap();
        }
        release.send(()).unwrap();
        ex.run_until(home).unwrap();
        rt.shutdown();
        for task in saturated {
            assert_eq!(ex.run_until(task), Err(Cancelled.into()));
        }
    }
}

#[test]
fn sustained_local_admission_leaves_a_turn_for_a_blocked_peer() {
    use std::{sync::mpsc, time::Duration};
    let limit = Duration::from_secs(5);
    for start in [
        Runtime::with_atomic_stealing,
        Runtime::with_atomic_slots,
        Runtime::with_embedded_wakes,
    ] {
        let rt = start(2, 128).unwrap();
        let ex = LocalExecutor::new();
        let pool = rt.spawner();
        let (signal, started) = mpsc::channel();
        let mut holds = Vec::new();
        let mut releases = Vec::new();
        for owner in 0..2 {
            let (unlock, wait) = mpsc::channel();
            releases.push(unlock);
            let signal = signal.clone();
            holds.push(
                pool.spawn_on(owner, async move {
                    signal.send(()).unwrap();
                    wait.recv_timeout(limit).unwrap();
                })
                .unwrap(),
            );
        }
        for _ in 0..2 {
            started.recv_timeout(limit).unwrap();
        }
        let done = Arc::new(AtomicUsize::new(0));
        let mut locals = Vec::new();
        for _ in 0..96 {
            let done = done.clone();
            locals.push(
                pool.spawn_on(1, async move {
                    done.fetch_add(1, Ordering::SeqCst);
                })
                .unwrap(),
            );
        }
        let target = pool
            .spawn_preferred(0, async move { done.load(Ordering::SeqCst) })
            .unwrap();
        releases[1].send(()).unwrap();
        let preceding = ex.run_until(target).unwrap();
        releases[0].send(()).unwrap();
        for job in holds.into_iter().chain(locals) {
            ex.run_until(job).unwrap();
        }
        rt.shutdown();
        // All local jobs are ready in a single poll. The thief has both
        // physical and admission room throughout the first busy cycle.
        assert!(
            preceding <= 33,
            "{preceding} local jobs ran before the steal"
        );
    }
}
