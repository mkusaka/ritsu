//! The forms of shutdown with threads of the operating system. The orders are in
//! shutdown_shuttle.rs, and the rules in closing_check.rs.
use ritsu_core_proto::{
    local::spawn_local,
    runtime::{block_on, Builder, Runtime, Spawner},
    scope::{Limits, Scope},
    source::sleep,
    task::JoinError,
};
use std::{
    future::{pending, Future},
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Barrier,
    },
    thread,
    time::{Duration, Instant},
};

/// Miri takes half a minute for the backtrace of one panic.
const LONG: Duration = Duration::from_secs(if cfg!(miri) { 600 } else { 60 });
const SHORT: Duration = Duration::from_millis(5);
const EVER: Duration = Duration::MAX;

fn runtime(workers: usize) -> Runtime {
    let builder = Builder::new(workers);
    #[cfg(feature = "replacement-candidate")]
    let builder = builder.replacement_candidate(
        std::env::var("RITSU_TEST_CANDIDATE_LAYOUT").as_deref() != Ok("shared"),
    );
    builder.build().unwrap()
}

/// Fails instead of hanging.
fn within(test: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let thread = thread::spawn(move || {
        test();
        let _ = done.send(());
    });
    match wait.recv_timeout(LONG) {
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("no progress"),
        _ => thread.join().unwrap(),
    }
}

/// Counts what is alive.
struct Payload(Arc<AtomicUsize>);
impl Payload {
    fn new(live: &Arc<AtomicUsize>) -> Self {
        live.fetch_add(1, SeqCst);
        Self(live.clone())
    }
}
impl Drop for Payload {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

#[test]
fn accepted_tasks_run_and_their_children_are_refused() {
    within(|| {
        let runtime = runtime(2);
        let gate = Arc::new(Barrier::new(3));
        // Both workers are busy, so the other tasks have not begun.
        let busy: Vec<_> = (0..2)
            .map(|_| {
                let gate = gate.clone();
                runtime.spawn(async move {
                    gate.wait();
                    loop {
                        let spawner = Spawner::current().unwrap();
                        match spawner.spawn(async {}).await {
                            Err(error) if error.is_closed() => break,
                            result => result.unwrap(),
                        }
                    }
                    // Local ones as well. The future is dropped at once.
                    let live = Arc::default();
                    let payload = Payload::new(&live);
                    spawn_local(async move { drop(payload) }).detach();
                    assert_eq!(live.load(SeqCst), 0);
                    1
                })
            })
            .collect();
        let queued: Vec<_> = (0..4)
            .map(|_| {
                runtime.spawn(async {
                    ritsu::coop::yield_now().await;
                    1
                })
            })
            .collect();
        gate.wait();
        runtime.shutdown_graceful(EVER, EVER).unwrap();
        for task in busy.into_iter().chain(queued) {
            assert!(task.is_finished());
            assert_eq!(block_on(task), Ok(1));
        }
    });
}

#[test]
fn local_tasks_are_waited_for() {
    within(|| {
        let runtime = runtime(2);
        let (gate, passed) = ritsu::channel::bounded::<()>(1);
        let live = Arc::default();
        let payload = Payload::new(&live);
        let (started, wait) = mpsc::channel();
        runtime
            .spawn(async move {
                spawn_local(async move {
                    passed.recv().await.unwrap();
                    drop(payload);
                })
                .detach();
                started.send(()).unwrap();
            })
            .detach();
        wait.recv().unwrap();
        let end = thread::spawn(move || runtime.shutdown_graceful(EVER, EVER));
        thread::sleep(SHORT * 4);
        assert!(!end.is_finished(), "a local task is left");
        gate.try_send(()).unwrap();
        end.join().unwrap().unwrap();
        assert_eq!(live.load(SeqCst), 0);
    });
}

#[test]
fn the_end_of_the_grace_cancels_and_then_leaves_a_worker_behind() {
    within(|| {
        // More than one portion.
        const MANY: usize = 1_000;
        let live = Arc::default();
        let calm = runtime(2);
        let tasks: Vec<_> = (0..if cfg!(miri) { 70 } else { MANY })
            .map(|_| {
                let payload = Payload::new(&live);
                calm.spawn(async move {
                    let _payload = payload;
                    pending::<()>().await;
                })
            })
            .collect();
        calm.shutdown_graceful(SHORT, EVER).unwrap();
        assert_eq!(live.load(SeqCst), 0);
        for task in tasks {
            assert_eq!(block_on(task), Err(JoinError::Cancelled));
        }

        let stuck = runtime(1);
        let (started, wait) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        let task = stuck.spawn(async move {
            started.send(()).unwrap();
            gate.recv_timeout(LONG).unwrap();
        });
        wait.recv().unwrap();
        let polls = Arc::new(AtomicUsize::new(0));
        let behind: Vec<_> = (0..3)
            .map(|_| {
                let (polls, payload) = (polls.clone(), Payload::new(&live));
                stuck.spawn(async move {
                    let _payload = payload;
                    polls.fetch_add(1, SeqCst);
                })
            })
            .collect();
        let error = stuck.shutdown_graceful(SHORT, SHORT).unwrap_err();
        assert_eq!(error.workers, [0]);
        // They stay until the worker comes back, and then it does not begin them.
        assert_eq!(live.load(SeqCst), 3);
        release.send(()).unwrap();
        assert_eq!(block_on(task), Ok(()));
        for task in behind {
            assert_eq!(block_on(task), Err(JoinError::Cancelled));
        }
        assert_eq!((live.load(SeqCst), polls.load(SeqCst)), (0, 0));
    });
}

/// A worker counts as gone only after it has destroyed what it cancels.
#[test]
fn a_worker_inside_the_destructor_of_a_cancelled_task_is_reported() {
    struct Slow(mpsc::Receiver<()>);
    impl Drop for Slow {
        fn drop(&mut self) {
            let _ = self.0.recv_timeout(LONG);
        }
    }
    within(|| {
        for local in [false, true] {
            let runtime = runtime(1);
            let (release, gate) = mpsc::channel();
            let slow = Slow(gate);
            let work = async move {
                let _slow = slow;
                pending::<()>().await;
            };
            if local {
                block_on(runtime.spawn(async { spawn_local(work).detach() })).unwrap();
            } else {
                runtime.spawn(work).detach();
            }
            let error = runtime.shutdown(SHORT * 20).unwrap_err();
            assert_eq!(error.workers, [0]);
            release.send(()).unwrap();
        }
    });
}

#[test]
fn a_destructor_and_join_waker_can_reenter_and_panic_during_shutdown() {
    use std::task::{Context, Wake, Waker};
    struct Callback(Spawner, mpsc::Sender<(&'static str, Result<(), JoinError>)>);
    impl Callback {
        fn call(&self, which: &'static str) {
            let refused = block_on(self.0.spawn(async {}));
            self.1.send((which, refused)).unwrap();
            panic!("{which}");
        }
    }
    struct Guard(Callback);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.call("drop");
        }
    }
    impl Wake for Callback {
        fn wake(self: Arc<Self>) {
            self.call("wake");
        }
    }
    within(|| {
        let runtime = runtime(1);
        let (tx, rx) = mpsc::channel();
        let guard = Guard(Callback(runtime.spawner(), tx.clone()));
        let mut task = runtime.spawn(async move {
            let _guard = guard;
            pending::<()>().await;
        });
        let peer = runtime.spawn(pending::<()>());
        let waker = Waker::from(Arc::new(Callback(runtime.spawner(), tx)));
        assert!(std::pin::Pin::new(&mut task)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        runtime.shutdown(LONG).unwrap();
        let mut calls: Vec<_> = rx.try_iter().collect();
        calls.sort_by_key(|call| call.0);
        assert_eq!(
            calls,
            [
                ("drop", Err(JoinError::Closed)),
                ("wake", Err(JoinError::Closed))
            ]
        );
        assert!(block_on(task).is_err());
        assert!(block_on(peer).unwrap_err().is_cancelled());
    });
}

#[test]
fn a_task_cannot_end_its_own_runtime_with_a_grace() {
    within(|| {
        for blocked in [false, true] {
            let runtime = runtime(2);
            let spawner = runtime.spawner();
            let end = move || {
                let _ = runtime.shutdown_graceful(EVER, EVER);
            };
            // Inside of a `block_on` the thread counts as outside, but it is still the worker.
            let task = spawner.spawn(async move {
                if blocked {
                    block_on(async move { end() });
                } else {
                    end();
                }
            });
            assert!(block_on(task).unwrap_err().is_panic());
            assert_eq!(block_on(spawner.spawn(async {})), Err(JoinError::Closed));
        }
    });
}

#[test]
fn a_task_can_end_its_own_runtime_without_a_grace() {
    within(|| {
        for background in [false, true] {
            let live = Arc::default();
            let runtime = runtime(3);
            let spawner = runtime.spawner();
            let others: Vec<_> = (0..10)
                .map(|_| {
                    let payload = Payload::new(&live);
                    runtime.spawn(async move {
                        let _payload = payload;
                        pending::<()>().await;
                    })
                })
                .collect();
            let task = spawner.spawn(async move {
                if background {
                    runtime.shutdown_background();
                } else {
                    // The other workers have ended, and this one is not named.
                    runtime.shutdown(EVER).unwrap();
                }
            });
            assert_eq!(block_on(task), Ok(()));
            for task in others {
                assert_eq!(block_on(task), Err(JoinError::Cancelled));
            }
            assert_eq!(live.load(SeqCst), 0);
        }
    });
}

// A cancelled task gives its place back. If the entrance was still open then, somebody who waits
// would get it. That needs many rounds to show.
#[test]
fn whoever_waits_for_a_place_is_refused() {
    within(|| {
        for round in 0..if cfg!(miri) { 3 } else { 300 } {
            let runtime = Builder::new(2).limit(2).build().unwrap();
            let held: Vec<_> = (0..2).map(|_| runtime.spawn(pending::<()>())).collect();
            let gate = Arc::new(Barrier::new(5));
            thread::scope(|scope| {
                for _ in 0..4 {
                    let (spawner, gate) = (runtime.spawner(), gate.clone());
                    scope.spawn(move || {
                        gate.wait();
                        let result = block_on(async { spawner.spawn_wait(async {}).await.await });
                        assert_eq!(result, Err(JoinError::Closed), "round {round}");
                    });
                }
                gate.wait();
                match round % 3 {
                    0 => runtime.shutdown_graceful(Duration::ZERO, EVER).unwrap(),
                    1 => runtime.shutdown(EVER).unwrap(),
                    _ => runtime.shutdown_background(),
                }
            });
            for task in held {
                assert_eq!(block_on(task), Err(JoinError::Cancelled));
            }
        }
    });
}

// Without an end of the grace, acceptance is a promise to run the task to its end.
#[test]
fn a_spawn_that_races_with_the_end_runs_or_is_refused() {
    within(|| {
        for round in 0..if cfg!(miri) { 2 } else { 48 } {
            let runtime = Builder::new(2).limit(4).build().unwrap();
            let gate = Arc::new(Barrier::new(4));
            let live = Arc::<AtomicUsize>::default();
            thread::scope(|scope| {
                for id in 0..3 {
                    let (spawner, gate, live) = (runtime.spawner(), gate.clone(), live.clone());
                    scope.spawn(move || {
                        gate.wait();
                        loop {
                            let payload = Payload::new(&live);
                            let job = async move {
                                ritsu::coop::yield_now().await;
                                drop(payload);
                            };
                            let task = if (id + round) % 3 == 0 {
                                block_on(spawner.spawn_wait(job))
                            } else {
                                spawner.spawn(job)
                            };
                            match block_on(task) {
                                Ok(()) => {}
                                Err(JoinError::Closed) => break,
                                Err(JoinError::Full) => thread::yield_now(),
                                Err(error) => panic!("{error:?}"),
                            }
                        }
                    });
                }
                gate.wait();
                runtime.shutdown_graceful(EVER, EVER).unwrap();
            });
            assert_eq!(live.load(SeqCst), 0);
        }
    });
}

#[test]
fn a_scope_gives_the_future_back_once_the_runtime_refuses() {
    within(|| {
        let runtime = runtime(1);
        let limits = Limits {
            tasks: Some(1),
            ..Limits::default()
        };
        let scope = Scope::new(runtime.spawner(), limits);
        runtime.shutdown_graceful(EVER, EVER).unwrap();
        let rejected = scope.try_spawn(async { 7 }).unwrap_err();
        assert_eq!(block_on(rejected.0), 7);
        assert_eq!(scope.used().tasks, Some(0));
    });
}

#[test]
fn an_idle_runtime_ends_long_before_the_limits() {
    within(|| {
        let runtime = runtime(4);
        block_on(runtime.spawn(async {})).unwrap();
        let begin = Instant::now();
        runtime.shutdown_graceful(LONG, LONG).unwrap();
        assert!(begin.elapsed() < LONG / 2);
    });
}

#[test]
fn whoever_waits_for_a_place_hears_of_the_end_at_once() {
    within(|| {
        let runtime = Builder::new(2).limit(1).build().unwrap();
        let (gate, passed) = ritsu::channel::bounded::<()>(1);
        let held = runtime.spawn(async move { passed.recv().await.unwrap() });
        let spawner = runtime.spawner();
        let mut wait = std::pin::pin!(spawner.spawn_wait(async {}));
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(wait.as_mut().poll(&mut context).is_pending());
        let end = thread::spawn(move || runtime.shutdown_graceful(EVER, EVER));
        // The task that has the place is still running.
        assert_eq!(block_on(block_on(wait)), Err(JoinError::Closed));
        assert!(!held.is_finished() && !end.is_finished());
        gate.try_send(()).unwrap();
        end.join().unwrap().unwrap();
        assert_eq!(block_on(held), Ok(()));
    });
}

#[test]
fn a_runtime_stops_with_timers_pending() {
    async fn register(timer: &mut ritsu_core_proto::source::Sleep) {
        std::future::poll_fn(|cx| {
            assert!(std::pin::Pin::new(&mut *timer).poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
    }
    within(|| {
        let first = runtime(2);
        let alive = Arc::new(());
        let (tx, rx) = mpsc::channel();
        for _ in 0..16 {
            let (alive, tx) = (alive.clone(), tx.clone());
            first
                .spawn(async move {
                    let mut timer = sleep(EVER);
                    register(&mut timer).await;
                    tx.send(timer).unwrap();
                    sleep(EVER).await;
                    drop(alive);
                })
                .detach();
        }
        let mut kept: Vec<_> = (0..16).map(|_| rx.recv_timeout(LONG).unwrap()).collect();
        first.shutdown(LONG).unwrap();
        assert_eq!(Arc::strong_count(&alive), 1);
        // Sleep has no reset. Repoll one escaped registration elsewhere and cancel the rest.
        let mut last = kept.pop().unwrap();
        drop(kept);
        let next = runtime(1);
        block_on(next.spawn(async move {
            register(&mut last).await;
            drop(last);
            sleep(SHORT).await;
        }))
        .unwrap();
        next.shutdown(LONG).unwrap();
    });
}

/// Whoever waits outside for a time still sees it come, whether the timer was set before the end or
/// after it.
#[test]
#[cfg_attr(miri, ignore = "the thread of the process queue never ends")]
fn a_time_comes_although_the_runtime_has_ended() {
    let time = Duration::from_millis(100);
    let limits = Limits {
        time: Some(time),
        ..Limits::default()
    };
    for set_before in [true, false] {
        within(move || {
            let runtime = runtime(1);
            let spawner = runtime.spawner();
            runtime.block_on(async {
                let begin = Instant::now();
                let early = set_before.then(|| Scope::new(spawner.clone(), limits));
                let mut wait = std::pin::pin!(sleep(time));
                let mut end = Some(thread::spawn({
                    let spawner = spawner.clone();
                    move || spawner.close()
                }));
                if !set_before {
                    end.take().unwrap().join().unwrap();
                    thread::sleep(SHORT);
                }
                wait.as_mut().await;
                assert!(begin.elapsed() >= time);
                let scope = early.unwrap_or_else(|| Scope::new(spawner, limits));
                scope.over().await;
                assert!(begin.elapsed() >= time);
                if let Some(end) = end {
                    end.join().unwrap();
                }
            });
        });
    }
}
