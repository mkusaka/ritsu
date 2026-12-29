//! Bounded, background and graceful shutdown with and without stealing.
//!
//! Limits that must expire are short. Limits that must not are far longer
//! than any schedule, so no result depends on how fast the machine is.
use ritsu::{coop, runtime::Spawner, LocalExecutor};
use std::{
    future::{pending, Future},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Barrier,
    },
    thread,
    time::Duration,
};

#[path = "support/runtimes.rs"]
mod runtimes;

const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(5);

fn bounded(body: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let worker = thread::spawn(move || {
        body();
        let _ = done.send(());
    });
    match wait.recv_timeout(LONG) {
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("no progress"),
        _ => worker.join().unwrap(),
    }
}

/// Counts live payloads.
struct Payload(Arc<AtomicUsize>);
impl Payload {
    fn new(live: &Arc<AtomicUsize>) -> Self {
        live.fetch_add(1, Ordering::SeqCst);
        Self(live.clone())
    }
}
impl Drop for Payload {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

// A slow machine can leave other workers in the report as well.
fn left_behind(result: Result<(), ritsu::runtime::ShutdownTimeout>, worker: usize) {
    let error = result.unwrap_err();
    assert!(error.workers().iter().any(|w| w.index() == worker));
}

/// The number of this worker, from the name of its thread.
fn this_worker() -> usize {
    let name = thread::current().name().unwrap().to_owned();
    name.rsplit('-').next().unwrap().parse().unwrap()
}

#[test]
fn an_abandoned_worker_is_reported_and_its_task_ends_after_its_poll() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(3, 4).unwrap();
            let (spawner, ex) = (rt.spawner(), LocalExecutor::new());
            let (live, polls) = (Arc::default(), Arc::<AtomicUsize>::default());
            let (send, wait) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let payload = Payload::new(&live);
            let blocked = rt
                .spawn(async move {
                    send.send(this_worker()).unwrap();
                    gate.recv_timeout(LONG).unwrap();
                    drop(payload);
                    7
                })
                .unwrap();
            let worker = wait.recv_timeout(LONG).unwrap();
            // Some of them can be queued behind the blocked one.
            let others: Vec<_> = (0..6)
                .map(|_| {
                    let (payload, polls) = (Payload::new(&live), polls.clone());
                    rt.spawn(async move {
                        polls.fetch_add(1, Ordering::SeqCst);
                        pending::<()>().await;
                        drop(payload);
                    })
                    .unwrap()
                })
                .collect();
            left_behind(rt.shutdown_timeout(SHORT), worker);
            assert!(live.load(Ordering::SeqCst) >= 1);
            assert!(spawner.spawn(async {}).unwrap_err().is_closed());
            let before = polls.load(Ordering::SeqCst);
            release.send(()).unwrap();
            assert_eq!(ex.run_until(blocked), Ok(7));
            for task in others {
                assert!(ex.run_until(task).unwrap_err().is_cancelled());
            }
            assert_eq!(live.load(Ordering::SeqCst), 0);
            assert_eq!(polls.load(Ordering::SeqCst), before, "polled after the end");
        }
    });
}

/// Present core only: the tasks of a worker stay with it.
#[test]
fn an_abandoned_worker_is_reported_and_cleans_up_after_its_poll() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(3, 4).unwrap();
            let spawner = rt.spawner();
            let ex = LocalExecutor::new();
            let (stuck, others) = (Arc::default(), Arc::default());
            let hold = |live| {
                let payload = Payload::new(live);
                async move {
                    pending::<()>().await;
                    drop(payload);
                }
            };
            // A started neighbour, the blocked task and one that cannot start.
            let started = spawner.spawn_on(1, hold(&stuck)).unwrap();
            let (send, wait) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let payload = Payload::new(&stuck);
            let blocked = spawner
                .spawn_on(1, async move {
                    send.send(()).unwrap();
                    gate.recv_timeout(LONG).unwrap();
                    drop(payload);
                    7
                })
                .unwrap();
            wait.recv_timeout(LONG).unwrap();
            let queued = spawner.spawn_on(1, hold(&stuck)).unwrap();
            let elsewhere: Vec<_> = [0, 2]
                .map(|id| spawner.spawn_on(id, hold(&others)).unwrap())
                .into();

            left_behind(rt.shutdown_timeout(SHORT), 1);
            for task in elsewhere {
                assert!(ex.run_until(task).unwrap_err().is_cancelled());
            }
            assert_eq!(others.load(Ordering::SeqCst), 0);
            assert_eq!(stuck.load(Ordering::SeqCst), 3);
            assert!(spawner.spawn_on(1, async {}).unwrap_err().is_closed());

            release.send(()).unwrap();
            assert_eq!(ex.run_until(blocked), Ok(7));
            assert!(ex.run_until(started).unwrap_err().is_cancelled());
            assert!(ex.run_until(queued).unwrap_err().is_cancelled());
            assert_eq!(stuck.load(Ordering::SeqCst), 0);
        }
    });
}

#[test]
fn a_blocking_destructor_counts_as_running() {
    struct Slow(mpsc::Sender<usize>, mpsc::Receiver<()>);
    impl Drop for Slow {
        fn drop(&mut self) {
            self.0.send(this_worker()).unwrap();
            self.1.recv_timeout(LONG).unwrap();
        }
    }
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(2, 2).unwrap();
            let (release, gate) = mpsc::channel();
            let (send, blocked) = mpsc::channel();
            let slow = Slow(send, gate);
            let task = rt
                .spawn(async move {
                    let _slow = slow;
                    pending::<()>().await;
                })
                .unwrap();
            let result = rt.shutdown_timeout(SHORT);
            left_behind(result, blocked.recv_timeout(LONG).unwrap());
            release.send(()).unwrap();
            let error = LocalExecutor::new().run_until(task).unwrap_err();
            assert!(error.is_cancelled());
        }
    });
}

#[test]
fn a_cooperative_runtime_stops_well_before_the_limit() {
    bounded(|| {
        for start in runtimes::both() {
            for limit in [LONG * 60, Duration::MAX] {
                let live = Arc::default();
                let rt = start(2, 8).unwrap();
                let tasks: Vec<_> = (0..8)
                    .map(|_| {
                        let payload = Payload::new(&live);
                        rt.spawn(async move {
                            let _payload = payload;
                            loop {
                                coop::yield_now().await;
                            }
                        })
                    })
                    .collect();
                rt.shutdown_timeout(limit).unwrap();
                assert_eq!(live.load(Ordering::SeqCst), 0);
                for task in tasks {
                    let result: Result<(), _> = LocalExecutor::new().run_until(task.unwrap());
                    assert!(result.unwrap_err().is_cancelled());
                }
            }
        }
    });
}

#[test]
fn a_runtime_can_be_disposed_of_on_its_own_worker() {
    bounded(|| {
        for start in runtimes::both() {
            for background in [true, false] {
                let rt = start(2, 4).unwrap();
                let spawner = rt.spawner();
                let live = Arc::default();
                let payload = Payload::new(&live);
                let other = spawner
                    .spawn(async move {
                        let _payload = payload;
                        pending::<()>().await;
                    })
                    .unwrap();
                let task = spawner
                    .spawn(async move {
                        if background {
                            rt.shutdown_background();
                        } else {
                            rt.shutdown_timeout(LONG * 60).unwrap();
                        }
                        Spawner::current().unwrap().spawn(async {}).is_err()
                    })
                    .unwrap();
                let ex = LocalExecutor::new();
                assert_eq!(ex.run_until(task), Ok(true));
                assert!(ex.run_until(other).unwrap_err().is_cancelled());
                assert_eq!(live.load(Ordering::SeqCst), 0);
            }
        }
    });
}

#[test]
fn a_graceful_shutdown_runs_accepted_tasks_and_refuses_their_children() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(2, 4).unwrap();
            let spawner = rt.spawner();
            let gate = Arc::new(Barrier::new(3));
            // Wait for both polls before submitting anything they could race to take.
            let busy: Vec<_> = (0..2)
                .map(|_| {
                    let gate = gate.clone();
                    let spawner = spawner.clone();
                    let job = async move {
                        gate.wait();
                        gate.wait();
                        // Observe the closure from inside an accepted task.
                        loop {
                            match spawner.spawn(async {}) {
                                Err(error) if error.is_closed() => return 1,
                                _ => coop::yield_now().await,
                            }
                        }
                    };
                    rt.spawn(job).unwrap()
                })
                .collect();
            gate.wait();
            let queued: Vec<_> = (0..4)
                .map(|_| {
                    let job = async {
                        coop::yield_now().await;
                        1
                    };
                    rt.spawn(job).unwrap()
                })
                .collect();
            gate.wait();
            rt.shutdown_graceful(Duration::MAX, Duration::MAX).unwrap();
            let ex = LocalExecutor::new();
            for task in busy.into_iter().chain(queued) {
                assert_eq!(ex.run_until(task), Ok(1));
            }
        }
    });
}

#[test]
fn the_grace_period_ends_in_cancellation_and_then_abandonment() {
    bounded(|| {
        for start in runtimes::both() {
            let live = Arc::default();
            let rt = start(2, 4).unwrap();
            let payload = Payload::new(&live);
            let task = rt
                .spawn(async move {
                    let _payload = payload;
                    pending::<()>().await;
                })
                .unwrap();
            rt.shutdown_graceful(SHORT, LONG * 60).unwrap();
            assert_eq!(live.load(Ordering::SeqCst), 0);
            let ex = LocalExecutor::new();
            assert!(ex.run_until(task).unwrap_err().is_cancelled());

            let rt = start(2, 4).unwrap();
            let (send, wait) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let task = rt
                .spawn(async move {
                    send.send(this_worker()).unwrap();
                    gate.recv_timeout(LONG).unwrap();
                })
                .unwrap();
            let worker = wait.recv_timeout(LONG).unwrap();
            left_behind(rt.shutdown_graceful(SHORT, SHORT), worker);
            release.send(()).unwrap();
            assert_eq!(ex.run_until(task), Ok(()));
        }
    });
}

// Without a deadline, acceptance is a promise to run the task to its end.
#[test]
fn a_submission_racing_a_graceful_shutdown_is_run_or_returned() {
    let rounds = if cfg!(miri) { 2 } else { 48 };
    bounded(move || {
        for start in runtimes::both() {
            for round in 0..rounds {
                let rt = start(2, 2).unwrap();
                let gate = Arc::new(Barrier::new(4));
                let live = Arc::<AtomicUsize>::default();
                thread::scope(|scope| {
                    for id in 0..3 {
                        let (spawner, gate, live) = (rt.spawner(), gate.clone(), live.clone());
                        scope.spawn(move || {
                            let ex = LocalExecutor::new();
                            gate.wait();
                            loop {
                                let payload = Payload::new(&live);
                                let job = async move {
                                    coop::yield_now().await;
                                    drop(payload);
                                };
                                let submitted = if (id + round) % 3 == 0 {
                                    ex.run_until(spawner.spawn_wait(job))
                                } else {
                                    spawner.spawn(job)
                                };
                                match submitted {
                                    Ok(task) => assert_eq!(ex.run_until(task), Ok(())),
                                    Err(error) if error.is_closed() => break,
                                    Err(_) => thread::yield_now(),
                                }
                            }
                        });
                    }
                    gate.wait();
                    rt.shutdown_graceful(Duration::MAX, Duration::MAX).unwrap();
                });
                assert_eq!(live.load(Ordering::SeqCst), 0);
            }
        }
    });
}

#[test]
fn a_bounded_shutdown_racing_submissions_drops_every_payload() {
    let rounds = if cfg!(miri) { 2 } else { 48 };
    bounded(move || {
        for start in runtimes::both() {
            for round in 0..rounds {
                let rt = start(2, 4).unwrap();
                let gate = Arc::new(Barrier::new(3));
                let live = Arc::<AtomicUsize>::default();
                thread::scope(|scope| {
                    for _ in 0..2 {
                        let (spawner, gate, live) = (rt.spawner(), gate.clone(), live.clone());
                        scope.spawn(move || {
                            let ex = LocalExecutor::new();
                            let mut tasks = Vec::new();
                            gate.wait();
                            loop {
                                let payload = Payload::new(&live);
                                match spawner.spawn(async move { drop(payload) }) {
                                    Ok(task) => tasks.push(task),
                                    Err(error) if error.is_closed() => break,
                                    Err(_) => thread::yield_now(),
                                }
                            }
                            // Every handle resolves, even without a join.
                            for task in tasks {
                                let _ = ex.run_until(task);
                            }
                        });
                    }
                    gate.wait();
                    if round % 2 == 0 {
                        rt.shutdown_background();
                    } else {
                        rt.shutdown_timeout(Duration::MAX).unwrap();
                    }
                });
                assert_eq!(live.load(Ordering::SeqCst), 0);
            }
        }
    });
}

#[test]
fn a_graceful_shutdown_on_its_own_worker_panics() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(2, 2).unwrap();
            let spawner = rt.spawner();
            let task = spawner.spawn(async move {
                let _ = rt.shutdown_graceful(Duration::ZERO, Duration::ZERO);
            });
            let error = LocalExecutor::new().run_until(task.unwrap()).unwrap_err();
            assert!(error.is_panic());
            assert!(spawner.spawn(async {}).unwrap_err().is_closed());
        }
    });
}

/// Stands still until the sender is dropped.
struct Stops(std::sync::Mutex<mpsc::Receiver<()>>);
impl std::task::Wake for Stops {
    fn wake(self: Arc<Self>) {
        let _ = self.0.lock().unwrap().recv();
    }
}

#[test]
fn a_waker_that_blocks_does_not_hold_up_a_bounded_shutdown() {
    use std::task::{Context, Waker};
    let forms: [fn(ritsu::Runtime); 3] = [
        |rt| rt.shutdown_background(),
        // A worker that ends can call the waker as well, and is reported then.
        |rt| drop(rt.shutdown_timeout(SHORT)),
        |rt| drop(rt.shutdown_graceful(SHORT, SHORT)),
    ];
    for start in runtimes::both() {
        for shut in forms {
            bounded(move || {
                let rt = start(1, 1).unwrap();
                let task = rt.spawn(pending::<()>()).unwrap();
                let (open, gate) = mpsc::channel::<()>();
                let blocks = Waker::from(Arc::new(Stops(gate.into())));
                let spawner = rt.spawner();
                let mut first = std::pin::pin!(spawner.spawn_wait(async {}));
                let waits = first.as_mut().poll(&mut Context::from_waker(&blocks));
                assert!(waits.is_pending());
                // Only the end of the shutdown can tell the main thread to open the gate.
                shut(rt);
                drop(open);
                let ex = LocalExecutor::new();
                assert!(ex.run_until(task).unwrap_err().is_cancelled());
                assert!(ex.run_until(first).unwrap_err().is_closed());
            });
        }
    }
}
