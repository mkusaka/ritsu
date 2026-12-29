//! Rejected, waiting and detached submissions with and without stealing.
#[path = "support/runtimes.rs"]
mod runtimes;
use ritsu::{
    runtime::{SpawnError, SpawnErrorKind},
    LocalExecutor, Runtime,
};
use std::{
    future::{pending, Future},
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Barrier,
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);

// A lost wakeup would hang. Turn that into a failure.
fn bounded(body: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let worker = thread::spawn(move || {
        body();
        let _ = done.send(());
    });
    match wait.recv_timeout(LIMIT) {
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("no progress"),
        _ => worker.join().unwrap(),
    }
}

// The error must be usable even though neither the future nor its output
// implements Debug.
struct Token(Arc<()>);
fn job(marker: &Arc<()>) -> impl Future<Output = Token> + Send + 'static {
    let token = Token(marker.clone());
    async move { token }
}
fn recover<F: Future<Output = Token>>(error: SpawnError<F>, kind: SpawnErrorKind) {
    assert_eq!(error.kind(), kind);
    assert_eq!(error.is_full(), kind == SpawnErrorKind::Full);
    assert_eq!(error.is_closed(), kind == SpawnErrorKind::Closed);
    assert_eq!(
        format!("{error:?}"),
        format!("SpawnError {{ kind: {kind:?}, .. }}")
    );
    let Token(marker) = LocalExecutor::new().run_until(error.into_inner());
    assert_eq!(Arc::strong_count(&marker), 2);
}

#[test]
fn every_rejection_returns_the_unstarted_future() {
    for start in runtimes::both() {
        let rt = start(2, 1).unwrap();
        let spawner = rt.spawner();
        let marker = Arc::new(());
        let mut group = rt.group();
        let mut set = rt.join_set();
        let held: Vec<_> = (0..2)
            .map(|_| spawner.spawn(pending::<()>()).unwrap())
            .collect();
        let mut reject_all = |kind| {
            let job = || job(&marker);
            recover(spawner.spawn(job()).err().unwrap(), kind);
            recover(spawner.spawn_on(1, job()).err().unwrap(), kind);
            recover(spawner.spawn_preferred(1, job()).err().unwrap(), kind);
            recover(group.spawn(job()).err().unwrap(), kind);
            recover(set.spawn(job()).err().unwrap(), kind);
            assert!(group.is_empty() && set.is_empty());
            let kind = SpawnErrorKind::InvalidWorker;
            recover(spawner.spawn_on(2, job()).err().unwrap(), kind);
            recover(spawner.spawn_preferred(2, job()).err().unwrap(), kind);
        };
        reject_all(SpawnErrorKind::Full);
        rt.shutdown();
        reject_all(SpawnErrorKind::Closed);
        drop(held);
        assert_eq!(Arc::strong_count(&marker), 1);
    }
}

#[test]
fn submissions_racing_shutdown_are_accepted_or_returned() {
    let rounds = if cfg!(miri) { 2 } else { 64 };
    for start in runtimes::both() {
        for _ in 0..rounds {
            let rt = start(2, 16).unwrap();
            let gate = Arc::new(Barrier::new(4));
            let marker = Arc::new(());
            thread::scope(|scope| {
                for _ in 0..3 {
                    let spawner = rt.spawner();
                    let gate = gate.clone();
                    let marker = marker.clone();
                    scope.spawn(move || {
                        let ex = LocalExecutor::new();
                        gate.wait();
                        loop {
                            match spawner.spawn(job(&marker)) {
                                // Accepted work finishes or is cancelled.
                                Ok(task) => drop(ex.run_until(task)),
                                Err(error) => {
                                    let closed = error.is_closed();
                                    drop(ex.run_until(error.into_inner()));
                                    if closed {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
                gate.wait();
                rt.shutdown();
            });
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    }
}

#[derive(Default)]
struct Parent(AtomicUsize);
impl Wake for Parent {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
impl Parent {
    fn poll<F: Future>(self: &Arc<Self>, future: Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(&Waker::from(self.clone())))
    }
    fn wakes(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

// A waiter is woken just after the result can be seen.
fn eventually<T: PartialEq + std::fmt::Debug>(read: impl Fn() -> T, expected: T) {
    let end = std::time::Instant::now() + LIMIT;
    while read() != expected && std::time::Instant::now() < end {
        thread::yield_now();
    }
    assert_eq!(read(), expected);
}

// Block the only worker so that no capacity returns until told to.
struct Held {
    release: mpsc::Sender<()>,
    task: ritsu::runtime::RemoteTask<()>,
}
impl Held {
    fn new(rt: &Runtime) -> Self {
        let (started, wait) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let task = rt
            .spawn(async move {
                started.send(()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
            })
            .unwrap();
        wait.recv_timeout(LIMIT).unwrap();
        Self { release, task }
    }
    fn finish(self) {
        self.release.send(()).unwrap();
        LocalExecutor::new().run_until(self.task).unwrap();
    }
}

#[test]
fn a_released_slot_wakes_the_oldest_waiter_and_a_dropped_one_passes_it_on() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 1).unwrap();
            let marker = Arc::new(());
            let held = Held::new(&rt);
            let parents: [Arc<Parent>; 3] = Default::default();
            let mut waits: Vec<_> = (0..3)
                .map(|_| Some(Box::pin(rt.spawn_wait(job(&marker)))))
                .collect();
            for (wait, parent) in waits.iter_mut().zip(&parents) {
                assert!(parent.poll(wait.as_mut().unwrap().as_mut()).is_pending());
            }
            // An unwoken waiter leaves without disturbing the others.
            assert_eq!(Arc::strong_count(&marker), 4);
            drop(waits[1].take());
            assert_eq!(Arc::strong_count(&marker), 3);
            held.finish();
            // Capacity returns before the join is visible, and wakes the oldest.
            eventually(|| parents.each_ref().map(|p| p.wakes()), [1, 0, 0]);
            drop(waits[0].take());
            eventually(|| parents.each_ref().map(|p| p.wakes()), [1, 0, 1]);
            let Poll::Ready(task) = parents[2].poll(waits[2].as_mut().unwrap().as_mut()) else {
                panic!("a free slot was refused");
            };
            drop(LocalExecutor::new().run_until(task.unwrap()).unwrap());
            drop(waits);
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    });
}

#[test]
fn a_failed_attempt_keeps_its_place() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 1).unwrap();
            let held = Held::new(&rt);
            let (first, second) = (Arc::<Parent>::default(), Arc::<Parent>::default());
            let mut a = std::pin::pin!(rt.spawn_wait(async { 1 }));
            let mut b = std::pin::pin!(rt.spawn_wait(async { 2 }));
            assert!(first.poll(a.as_mut()).is_pending());
            assert!(second.poll(b.as_mut()).is_pending());
            held.finish();
            // Another submission takes the slot offered to the first waiter.
            let held = Held::new(&rt);
            assert!(first.poll(a.as_mut()).is_pending());
            held.finish();
            eventually(|| (first.wakes(), second.wakes()), (2, 0));
        }
    });
}

#[test]
fn shutdown_returns_every_waiting_future() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(2, 1).unwrap();
            let marker = Arc::new(());
            let held: Vec<_> = (0..2).map(|_| rt.spawn(pending::<()>()).unwrap()).collect();
            let (ready, wait) = mpsc::channel();
            thread::scope(|scope| {
                for _ in 0..4 {
                    let spawner = rt.spawner();
                    let ready = ready.clone();
                    let marker = &marker;
                    scope.spawn(move || {
                        let mut submit = Box::pin(spawner.spawn_wait(job(marker)));
                        let parent = Arc::<Parent>::default();
                        assert!(parent.poll(submit.as_mut()).is_pending());
                        ready.send(()).unwrap();
                        let error = LocalExecutor::new().run_until(submit).unwrap_err();
                        assert!(error.is_closed());
                        drop(LocalExecutor::new().run_until(error.into_inner()));
                    });
                }
                for _ in 0..4 {
                    wait.recv_timeout(LIMIT).unwrap();
                }
                rt.shutdown();
            });
            drop(held);
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    });
}

#[test]
fn competing_waiters_with_cancellation_all_finish() {
    let jobs = if cfg!(miri) { 6 } else { 60 };
    bounded(move || {
        for start in runtimes::both() {
            for (workers, capacity) in [(1, 1), (2, 1), (3, 2)] {
                let rt = start(workers, capacity).unwrap();
                let ran = Arc::new(AtomicUsize::new(0));
                thread::scope(|scope| {
                    for _ in 0..4 {
                        let spawner = rt.spawner();
                        let ran = ran.clone();
                        scope.spawn(move || {
                            let ex = LocalExecutor::new();
                            let children: Vec<_> = (0..3)
                                .map(|child| {
                                    let spawner = spawner.clone();
                                    let ran = ran.clone();
                                    ex.spawn_local(async move {
                                        for i in 0..jobs {
                                            if (i + child) % 3 == 0 {
                                                // Abandon after one or two polls, possibly
                                                // while holding a wakeup.
                                                let mut wait =
                                                    Box::pin(spawner.spawn_wait(async {}));
                                                let mut left = 1 + i % 2;
                                                std::future::poll_fn(|cx| {
                                                    left -= 1;
                                                    match wait.as_mut().poll(cx) {
                                                        Poll::Pending if left > 0 => Poll::Pending,
                                                        _ => Poll::Ready(()),
                                                    }
                                                })
                                                .await;
                                            }
                                            let ran = ran.clone();
                                            spawner
                                                .spawn_wait(async move {
                                                    ritsu::coop::yield_now().await;
                                                    ran.fetch_add(1, Ordering::Relaxed);
                                                })
                                                .await
                                                .unwrap()
                                                .await
                                                .unwrap();
                                        }
                                    })
                                })
                                .collect();
                            ex.run_until(async {
                                for child in children {
                                    child.await.unwrap();
                                }
                            });
                        });
                    }
                });
                assert_eq!(ran.load(Ordering::Relaxed), 12 * jobs);
            }
        }
    });
}

#[test]
fn collections_and_worker_tasks_wait_for_capacity() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(2, 2).unwrap();
            let spawner = rt.spawner();
            let mut group = rt.group();
            let mut set = rt.join_set();
            let ex = LocalExecutor::new();
            let total = ex.run_until(async {
                for i in 0..64 {
                    group.spawn_wait(async move { i }).await.unwrap();
                    set.spawn_wait(async move { i }).await.unwrap();
                }
                // Finished children hold no capacity, so a task may wait too.
                let nested = rt
                    .spawn_wait(async move { spawner.spawn_wait(async { 7 }).await.unwrap().await })
                    .await
                    .unwrap();
                let mut total = nested.await.unwrap().unwrap();
                while let Some(value) = group.join_next().await {
                    total += value.unwrap();
                }
                while let Some((_, value)) = set.join_next().await {
                    total += value.unwrap();
                }
                total
            });
            assert_eq!(total, 7 + 2 * (63 * 64 / 2));
            rt.shutdown();
            let error = ex.run_until(group.spawn_wait(async { 3 })).unwrap_err();
            assert_eq!(ex.run_until(error.into_inner()), 3);
            let error = ex.run_until(set.spawn_wait(async { 4 })).unwrap_err();
            assert_eq!(ex.run_until(error.into_inner()), 4);
            assert!(group.is_empty() && set.is_empty());
        }
    });
}

// Reports the thread that destroyed it, then fails.
struct Bomb(mpsc::Sender<thread::ThreadId>);
impl Drop for Bomb {
    fn drop(&mut self) {
        self.0.send(thread::current().id()).unwrap();
        panic!("faulty destructor");
    }
}

#[test]
fn a_detached_task_finishes_and_its_result_is_discarded_in_isolation() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 1).unwrap();
            let ex = LocalExecutor::new();
            for failing in [false, true] {
                let (send, received) = mpsc::channel();
                let (started, wait) = mpsc::channel();
                let (release, gate) = mpsc::channel();
                let mut task = rt
                    .spawn(async move {
                        started.send(()).unwrap();
                        ritsu::coop::yield_now().await;
                        gate.recv_timeout(LIMIT).unwrap();
                        if failing {
                            std::panic::panic_any(Bomb(send));
                        }
                        Bomb(send)
                    })
                    .unwrap();
                wait.recv_timeout(LIMIT).unwrap();
                // Detaching releases a registered parent.
                let parent = Arc::<Parent>::default();
                assert!(parent.poll(Pin::new(&mut task)).is_pending());
                task.detach();
                assert_eq!(Arc::strong_count(&parent), 1);
                release.send(()).unwrap();
                let owner = received.recv_timeout(LIMIT).unwrap();
                assert_ne!(owner, thread::current().id());
                let next = ex.run_until(rt.spawn_wait(async { thread::current().id() }));
                assert_eq!(ex.run_until(next.unwrap()), Ok(owner));
                eventually(|| parent.wakes(), 0);
            }
            // Detaching a finished task discards its result here.
            let (send, received) = mpsc::channel();
            let task = rt.spawn(async move { Bomb(send) }).unwrap();
            let barrier = ex.run_until(rt.spawn_wait(async {})).unwrap();
            ex.run_until(barrier).unwrap();
            task.detach();
            assert_eq!(received.try_recv().unwrap(), thread::current().id());
        }
    });
}

#[test]
fn abort_handles_and_shutdown_still_cancel_a_detached_task() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 2).unwrap();
            let marker = Arc::new(());
            let hold = || {
                let marker = marker.clone();
                async move {
                    pending::<()>().await;
                    drop(marker);
                }
            };
            let task = rt.spawn(hold()).unwrap();
            let abort = task.abort_handle();
            task.detach();
            rt.spawn(hold()).unwrap().detach();
            abort.abort();
            let next = LocalExecutor::new().run_until(rt.spawn_wait(async {}));
            LocalExecutor::new().run_until(next.unwrap()).unwrap();
            assert_eq!(Arc::strong_count(&marker), 2);
            rt.shutdown();
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    });
}

#[test]
fn a_compact_abort_handle_outlives_detach() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 2).unwrap();
            let ex = LocalExecutor::new();
            let (dropped, cancelled) = mpsc::channel::<()>();
            let mut task = rt
                .spawn(async move {
                    let _dropped = dropped;
                    pending::<()>().await;
                })
                .unwrap();
            let parent = Arc::<Parent>::default();
            assert!(parent.poll(Pin::new(&mut task)).is_pending());
            let abort = task.compact_abort_handle();
            task.detach();
            assert_eq!(Arc::strong_count(&parent), 1);
            assert_eq!(cancelled.try_recv(), Err(mpsc::TryRecvError::Empty));
            abort.abort();
            assert_eq!(
                cancelled.recv_timeout(Duration::from_secs(10)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            // A finishing task still discards its output on the worker.
            for early in [false, true] {
                let (send, received) = mpsc::channel();
                let (release, gate) = mpsc::channel();
                let mut task = rt
                    .spawn(async move {
                        gate.recv_timeout(LIMIT).unwrap();
                        Bomb(send)
                    })
                    .unwrap();
                let abort = task.compact_abort_handle();
                if early {
                    release.send(()).unwrap();
                    let barrier = ex.run_until(rt.spawn_wait(async {})).unwrap();
                    ex.run_until(barrier).unwrap();
                }
                task.detach();
                if !early {
                    release.send(()).unwrap();
                }
                let owner = received.recv_timeout(LIMIT).unwrap();
                assert_eq!(owner == thread::current().id(), early);
                abort.abort();
                let next = ex.run_until(rt.spawn_wait(async { 3 })).unwrap();
                assert_eq!(ex.run_until(next), Ok(3));
            }
        }
    });
}

/// Present core only: a vacancy selects the general and one worker's wait line.
#[test]
fn a_slot_wakes_only_waiters_able_to_use_it() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(2, 1).unwrap();
            let spawner = rt.spawner();
            let ex = LocalExecutor::new();
            // Occupied but idle, so nothing is left to steal.
            let hold = |id| {
                let (started, wait) = mpsc::channel();
                let task = spawner.spawn_on(id, async move {
                    started.send(()).unwrap();
                    pending::<()>().await;
                });
                wait.recv_timeout(LIMIT).unwrap();
                task.unwrap()
            };
            let release = |task: ritsu::runtime::RemoteTask<()>| {
                task.abort();
                assert!(ex.run_until(task).unwrap_err().is_cancelled());
            };
            let mut held = [Some(hold(0)), Some(hold(1))];
            let marker = Arc::new(());
            let parents: [Arc<Parent>; 4] = Default::default();
            let wakes = || parents.each_ref().map(|p| p.wakes());
            let mut fixed = [0, 1].map(|id| Box::pin(spawner.spawn_on_wait(id, job(&marker))));
            let mut preferred = Box::pin(spawner.spawn_preferred_wait(1, job(&marker)));
            let mut any = Box::pin(spawner.spawn_wait(job(&marker)));
            for (wait, parent) in fixed.iter_mut().zip(&parents) {
                assert!(parent.poll(wait.as_mut()).is_pending());
            }
            assert!(parents[2].poll(preferred.as_mut()).is_pending());
            assert!(parents[3].poll(any.as_mut()).is_pending());

            // Both kinds of waiter hear of the slot, but not the other worker.
            release(held[1].take().unwrap());
            eventually(wakes, [0, 1, 0, 1]);
            // The loser keeps its place and is told again.
            held[1] = Some(hold(1));
            assert!(parents[1].poll(fixed[1].as_mut()).is_pending());
            assert!(parents[3].poll(any.as_mut()).is_pending());
            release(held[1].take().unwrap());
            eventually(wakes, [0, 2, 0, 2]);
            // A departing waiter passes the slot on within its line.
            let [zero, one] = fixed;
            drop(one);
            eventually(wakes, [0, 2, 1, 2]);
            let Poll::Ready(task) = parents[2].poll(preferred.as_mut()) else {
                panic!("a free slot was refused");
            };
            drop(ex.run_until(task.unwrap()).unwrap());
            drop((any, preferred));

            // Shutdown answers waiters of either kind.
            rt.shutdown();
            eventually(|| parents[0].wakes(), 1);
            let error = ex.run_until(zero).unwrap_err();
            recover_closed(error);
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    });
}
fn recover_closed<F: Future<Output = Token>>(error: SpawnError<F>) {
    assert!(error.is_closed());
    drop(LocalExecutor::new().run_until(error.into_inner()));
}

#[test]
fn waiters_of_every_kind_race_and_all_finish() {
    race_waiters(false);
}

/// Present core only: a task can be tied to a worker.
#[test]
fn pinned_waiters_race_movable_ones_and_all_finish_in_place() {
    race_waiters(true);
}

fn race_waiters(in_place: bool) {
    let jobs = if cfg!(miri) { 4 } else { 60 };
    bounded(move || {
        for start in runtimes::both() {
            let rt = start(3, 1).unwrap();
            let owners = [0, 1, 2].map(|id| {
                in_place.then(|| {
                    let task = rt.spawner().spawn_on(id, async { thread::current().id() });
                    LocalExecutor::new().run_until(task.unwrap()).unwrap()
                })
            });
            thread::scope(|scope| {
                for id in 0..6 {
                    let spawner = rt.spawner();
                    let owner = owners[id % 3];
                    scope.spawn(move || {
                        let ex = LocalExecutor::new();
                        for i in 0..jobs {
                            let whoami = async {
                                ritsu::coop::yield_now().await;
                                thread::current().id()
                            };
                            ex.run_until(async {
                                let place = id % 3;
                                match i % 3 {
                                    0 => {
                                        let task = spawner.spawn_on_wait(place, whoami).await;
                                        let ran = task.unwrap().await.unwrap();
                                        assert!(owner.is_none_or(|owner| ran == owner));
                                    }
                                    1 => {
                                        let task = spawner.spawn_preferred_wait(place, whoami);
                                        task.await.unwrap().await.unwrap();
                                    }
                                    _ => {
                                        let task = spawner.spawn_wait(whoami).await;
                                        task.unwrap().await.unwrap();
                                    }
                                }
                            });
                        }
                    });
                }
            });
            let ex = LocalExecutor::new();
            let spawner = rt.spawner();
            let unknown = SpawnErrorKind::InvalidWorker;
            let error = ex.run_until(spawner.spawn_on_wait(3, async { 5 }));
            assert_eq!(error.as_ref().unwrap_err().kind(), unknown);
            assert_eq!(ex.run_until(error.unwrap_err().into_inner()), 5);
            let error = ex.run_until(spawner.spawn_preferred_wait(3, async { 6 }));
            assert_eq!(error.unwrap_err().kind(), unknown);
        }
    });
}

// The thief frees a slot on its victim, which only the victim's line can use.
/// Present core only: a worker has a capacity of its own, and a steal frees a place there.
#[test]
fn a_steal_wakes_a_waiter_for_the_victim() {
    bounded(|| {
        // The first runtime does not steal.
        for start in &runtimes::ALL[1..] {
            let rt = start(2, 2).unwrap();
            let spawner = rt.spawner();
            let ex = LocalExecutor::new();
            let block = |id| {
                let (started, wait) = mpsc::channel();
                let (release, gate) = mpsc::channel::<()>();
                let task = spawner.spawn_on(id, async move {
                    started.send(()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                });
                wait.recv_timeout(LIMIT).unwrap();
                (release, task.unwrap())
            };
            let (victim, thief) = (block(0), block(1));
            let movable = spawner.spawn_preferred(0, async {}).unwrap();
            let parent = Arc::<Parent>::default();
            let mut wait = Box::pin(spawner.spawn_on_wait(0, async { 9 }));
            assert!(parent.poll(wait.as_mut()).is_pending());
            // The victim stays blocked. Only the steal can make room.
            thief.0.send(()).unwrap();
            let task = ex.run_until(wait).unwrap();
            ex.run_until(movable).unwrap();
            victim.0.send(()).unwrap();
            assert_eq!(ex.run_until(task), Ok(9));
            ex.run_until(victim.1).unwrap();
            ex.run_until(thief.1).unwrap();
        }
    });
}

// The callback polls its own admission again while the close loop still
// owns the detached batch. It must be able to register and withdraw under
// the original key, even if an earlier callback panicked.
struct Repoll(std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>);
impl Wake for Repoll {
    fn wake(self: Arc<Self>) {
        let action = self.0.lock().unwrap().take().unwrap();
        action();
    }
}

#[test]
fn graceful_close_allows_synchronous_rescan_inside_the_detached_batch() {
    struct Panic;
    impl Wake for Panic {
        fn wake(self: Arc<Self>) {
            panic!("earlier admission observer");
        }
    }

    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 1).unwrap();
            let held = rt.spawn(pending::<()>()).unwrap();
            let first = rt.spawner();
            let mut earlier = Box::pin(first.spawn_wait(pending::<()>()));
            let panic = Waker::from(Arc::new(Panic));
            assert!(earlier
                .as_mut()
                .poll(&mut Context::from_waker(&panic))
                .is_pending());

            let spawner = rt.spawner();
            let marker = Arc::new(());
            let payload = job(&marker);
            let mut wait = Box::pin(async move { spawner.spawn_wait(payload).await });
            let repoll = Arc::new(Repoll(std::sync::Mutex::new(None)));
            let wake = Waker::from(repoll.clone());
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            let (done, delivered) = mpsc::channel();
            *repoll.0.lock().unwrap() = Some(Box::new(move || {
                let parent = Arc::<Parent>::default();
                let Poll::Ready(Err(error)) = parent.poll(wait.as_mut()) else {
                    panic!("a closed retry must return its future");
                };
                recover_closed(error);
                done.send(parent).unwrap();
            }));

            rt.shutdown_graceful(Duration::ZERO, LIMIT).unwrap();
            let parent = delivered.recv_timeout(LIMIT).unwrap();
            // The registration of the poll is gone. Whoever answers on another thread may have seen
            // it and called the waker once more.
            eventually(|| Arc::strong_count(&parent), 1);
            assert_eq!(Arc::strong_count(&marker), 1);
            drop((held, earlier));
        }
    });
}

/// Present core only: a worker has a capacity of its own, and a steal frees a place there.
#[test]
fn a_thief_stopped_inside_a_vacancy_callback_never_polls_its_new_job() {
    transfer_callback(TransferEnd::Close);
}

/// Present core only: a worker has a capacity of its own, and a steal frees a place there.
#[test]
fn abort_during_transfer_leaves_the_refilled_source_untouched() {
    transfer_callback(TransferEnd::Abort);
}

/// Present core only: a worker has a capacity of its own, and a steal frees a place there.
#[test]
fn withdrawal_during_transfer_drops_the_body_with_an_escaped_abort_handle() {
    transfer_callback(TransferEnd::Withdraw);
}

enum TransferEnd {
    Close,
    Abort,
    Withdraw,
}

fn transfer_callback(end: TransferEnd) {
    use std::cell::RefCell;

    struct Cleanup(mpsc::Sender<()>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    struct Gate {
        entered: mpsc::Sender<()>,
        resume: std::sync::Mutex<mpsc::Receiver<()>>,
        retired: mpsc::Sender<()>,
    }
    impl Wake for Gate {
        fn wake(self: Arc<Self>) {
            thread_local! {
                static RETIRED: RefCell<Option<Cleanup>> = const { RefCell::new(None) };
            }
            RETIRED.with(|slot| *slot.borrow_mut() = Some(Cleanup(self.retired.clone())));
            self.entered.send(()).unwrap();
            self.resume.lock().unwrap().recv_timeout(LIMIT).unwrap();
        }
    }

    bounded(move || {
        for start in &runtimes::ALL[1..] {
            let rt = start(2, 2).unwrap();
            let spawner = rt.spawner();
            let hold = |id| {
                let (started, wait) = mpsc::channel();
                let (release, gate) = mpsc::channel::<()>();
                let task = spawner.spawn_on(id, async move {
                    started.send(()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                });
                wait.recv_timeout(LIMIT).unwrap();
                (release, task.unwrap())
            };
            let (victim, thief) = (hold(0), hold(1));
            let polls = Arc::new(AtomicUsize::new(0));
            let seen = polls.clone();
            let (notify, cleaned) = mpsc::channel();
            let cleanup = Cleanup(notify);
            let movable = spawner
                .spawn_preferred(0, async move {
                    seen.fetch_add(1, Ordering::Relaxed);
                    drop(cleanup);
                })
                .unwrap();
            let mut wait = Box::pin(spawner.spawn_on_wait(0, async {}));
            let (entered, inside) = mpsc::channel();
            let (release, resume) = mpsc::channel();
            let (retired, exited) = mpsc::channel();
            let wake = Waker::from(Arc::new(Gate {
                entered,
                resume: std::sync::Mutex::new(resume),
                retired,
            }));
            assert!(wait
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            thief.0.send(()).unwrap();
            inside.recv_timeout(LIMIT).unwrap();

            if matches!(end, TransferEnd::Abort) {
                // The thief owns the held job, but has not installed it.
                // Refill the original inbox before aborting through a
                // separate handle, then repeat the request after cleanup.
                drop(wait);
                let replacement = spawner.spawn_on(0, async { 17 }).unwrap();
                let abort = movable.abort_handle();
                abort.abort();
                release.send(()).unwrap();
                let ex = LocalExecutor::new();
                assert!(ex.run_until(movable).unwrap_err().is_cancelled());
                assert_eq!(polls.load(Ordering::Relaxed), 0);
                abort.abort();
                victim.0.send(()).unwrap();
                assert_eq!(ex.run_until(replacement), Ok(17));
                ex.run_until(victim.1).unwrap();
                ex.run_until(thief.1).unwrap();
                rt.shutdown();
                continue;
            }

            // Both workers remain blocked until shutdown has returned.
            let timeout = rt.shutdown_timeout(Duration::ZERO).unwrap_err();
            assert_eq!(timeout.workers().len(), 2);
            let ex = LocalExecutor::new();
            if matches!(end, TransferEnd::Withdraw) {
                let mut movable = movable;
                let abort = movable.abort_handle();
                let parent = Arc::<Parent>::default();
                assert!(parent.poll(Pin::new(&mut movable)).is_pending());
                drop(movable);
                assert_eq!(Arc::strong_count(&parent), 1);
                release.send(()).unwrap();
                victim.0.send(()).unwrap();
                cleaned.recv_timeout(LIMIT).unwrap();
                // The worker stack and all task-owned references are gone
                // before we try to upgrade the escaped handle again.
                exited.recv_timeout(LIMIT).unwrap();
                abort.abort();
                eventually(|| parent.wakes(), 0);
                assert!(cleaned.try_recv().is_err());
            } else {
                release.send(()).unwrap();
                victim.0.send(()).unwrap();
                assert!(ex.run_until(movable).unwrap_err().is_cancelled());
            }
            assert_eq!(polls.load(Ordering::Relaxed), 0);
            assert!(ex.run_until(wait).unwrap_err().is_closed());
            let _ = ex.run_until(victim.1);
            let _ = ex.run_until(thief.1);
        }
    });
}

#[test]
fn replacing_an_observer_can_close_admission_before_the_retry() {
    struct Close(std::sync::Mutex<Option<Runtime>>);
    impl Wake for Close {
        fn wake(self: Arc<Self>) {
            panic!("the first observer should be displaced");
        }
    }
    impl Drop for Close {
        fn drop(&mut self) {
            let runtime = self.0.get_mut().unwrap().take().unwrap();
            runtime.shutdown();
        }
    }

    bounded(|| {
        for start in runtimes::both() {
            for pinned in [false, true] {
                let rt = start(1, 1).unwrap();
                let held = rt.spawn(pending::<()>()).unwrap();
                let spawner = rt.spawner();
                let marker = Arc::new(());
                let payload = job(&marker);
                let mut wait = std::pin::pin!(async {
                    if pinned {
                        spawner.spawn_on_wait(0, payload).await
                    } else {
                        spawner.spawn_wait(payload).await
                    }
                });
                let old = Waker::from(Arc::new(Close(std::sync::Mutex::new(Some(rt)))));
                assert!(wait
                    .as_mut()
                    .poll(&mut Context::from_waker(&old))
                    .is_pending());
                // The queue has the last reference. Replacing it runs
                // shutdown inside register, before submit sees Closed.
                drop(old);
                let next = Arc::<Parent>::default();
                let Poll::Ready(Err(error)) = next.poll(wait.as_mut()) else {
                    panic!("a close during registration must prevent another wait");
                };
                eventually(|| next.wakes(), 1);
                assert!(error.is_closed());
                let ex = LocalExecutor::new();
                let Token(value) = ex.run_until(error.into_inner());
                assert!(Arc::ptr_eq(&marker, &value));
                assert!(ex.run_until(held).unwrap_err().is_cancelled());
            }
        }
    });
}

#[test]
fn a_release_during_registration_forwards_the_selected_retry() {
    use std::sync::Mutex;

    struct Release {
        held: Mutex<Option<Held>>,
        selected: Mutex<mpsc::Receiver<()>>,
    }
    impl Wake for Release {
        fn wake(self: Arc<Self>) {
            panic!("the earlier registration must be displaced");
        }
    }
    impl Drop for Release {
        fn drop(&mut self) {
            self.held.get_mut().unwrap().take().unwrap().finish();
            self.selected
                .get_mut()
                .unwrap()
                .recv_timeout(LIMIT)
                .unwrap();
        }
    }
    struct Selected(mpsc::Sender<()>);
    impl Wake for Selected {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
        }
    }

    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 1).unwrap();
            let (selected, wait) = mpsc::channel();
            let old = Waker::from(Arc::new(Release {
                held: Mutex::new(Some(Held::new(&rt))),
                selected: Mutex::new(wait),
            }));
            let mut first = std::pin::pin!(rt.spawn_wait(pending::<()>()));
            let mut later = std::pin::pin!(rt.spawn_wait(pending::<()>()));
            let younger = Arc::<Parent>::default();
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(&old))
                .is_pending());
            assert!(younger.poll(later.as_mut()).is_pending());
            drop(old);
            // Dropping the displaced observer frees the occupied seat.
            // The new observer is selected before submit can claim it.
            let next = Waker::from(Arc::new(Selected(selected)));
            let result = first.as_mut().poll(&mut Context::from_waker(&next));
            let Poll::Ready(Ok(job)) = result else {
                panic!("the replacement must acquire the free seat");
            };
            // Its registration is already gone, so ticket drop must
            // forward to the younger observer despite successful submit.
            eventually(|| younger.wakes(), 1);
            assert!(younger.poll(later.as_mut()).is_pending());
            job.abort();
            assert!(rt.block_on(job).unwrap_err().is_cancelled());
        }
    });
}

#[test]
fn stale_wakes_and_abort_handles_cannot_reclaim_a_reused_seat() {
    use std::future::poll_fn;

    bounded(|| {
        for start in runtimes::ALL {
            let rt = start(1, 1).unwrap();
            let (started, wait) = mpsc::channel();
            let mut signal = Some(started);
            let mut old = rt
                .spawn(poll_fn(move |cx| {
                    if let Some(tx) = signal.take() {
                        tx.send(cx.waker().clone()).unwrap();
                    }
                    Poll::<()>::Pending
                }))
                .unwrap();
            let stale = wait.recv_timeout(LIMIT).unwrap();
            let abort = old.abort_handle();
            let compact = old.compact_abort_handle();
            old.abort();
            assert!(rt.block_on(old).unwrap_err().is_cancelled());

            // One worker, one seat. The new job must occupy that exact seat.
            let (resume, mut value) = ritsu::channel::oneshot::channel();
            let (started, wait) = mpsc::channel();
            let mut signal = Some(started);
            let new = rt
                .spawn(poll_fn(move |cx| {
                    let result = Pin::new(&mut value).poll(cx);
                    if let Some(tx) = signal.take() {
                        tx.send(()).unwrap();
                    }
                    result
                }))
                .unwrap();
            wait.recv_timeout(LIMIT).unwrap();
            stale.wake_by_ref();
            abort.abort();
            compact.abort();
            stale.wake();
            drop((abort, compact));
            let marker = Arc::new(());
            recover(rt.spawn(job(&marker)).err().unwrap(), SpawnErrorKind::Full);
            resume.send(17).unwrap();
            assert_eq!(rt.block_on(new).unwrap().unwrap(), 17);
            Held::new(&rt).finish();
        }
    });
}

#[test]
fn a_release_callback_can_refill_the_lane_after_the_old_join_settled() {
    bounded(|| {
        for start in runtimes::ALL {
            let rt = start(1, 1).unwrap();
            let (started, running) = mpsc::channel();
            let mut old = rt
                .spawn(async move {
                    started.send(()).unwrap();
                    pending::<()>().await;
                })
                .unwrap();
            running.recv_timeout(LIMIT).unwrap();
            let abort = old.abort_handle();
            let parent = Arc::<Parent>::default();
            assert!(parent.poll(Pin::new(&mut old)).is_pending());

            let spawner = rt.spawner();
            let (done, delivered) = mpsc::channel();
            let observer = parent.clone();
            let action = move || {
                let old = observer.poll(Pin::new(&mut old));
                let job = spawner.spawn(async { 41 }).map_err(|error| error.kind());
                done.send((old, job)).unwrap();
            };
            let repoll = Repoll(std::sync::Mutex::new(Some(Box::new(action))));
            let wake = Waker::from(Arc::new(repoll));
            let mut waiting = std::pin::pin!(rt.spawn_wait(pending::<()>()));
            assert!(waiting
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            abort.abort();
            let (old, next) = delivered.recv_timeout(LIMIT).unwrap();
            assert!(matches!(old, Poll::Ready(Err(error)) if error.is_cancelled()));
            assert_eq!(rt.block_on(next.unwrap()).unwrap(), 41);
        }
    });
}

#[test]
fn panicking_observers_cannot_strand_the_next_waiter() {
    bounded(|| {
        for start in runtimes::ALL {
            let rt = start(1, 1).unwrap();
            let held = Held::new(&rt);
            let mut first = std::pin::pin!(rt.spawn_wait(pending::<()>()));
            let mut second = std::pin::pin!(rt.spawn_wait(async { 7 }));
            let mut third = std::pin::pin!(rt.spawn_wait(pending::<()>()));
            let fail = Repoll(std::sync::Mutex::new(Some(Box::new(|| panic!("first")))));
            let wake = Waker::from(Arc::new(fail));
            let chosen = Arc::<Parent>::default();
            let later = Arc::<Parent>::default();
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            assert!(chosen.poll(second.as_mut()).is_pending());
            assert!(later.poll(third.as_mut()).is_pending());
            held.finish();
            eventually(|| chosen.wakes(), 1);
            eventually(|| later.wakes(), 0);
            let task = rt.block_on(second).unwrap();
            assert_eq!(rt.block_on(task).unwrap(), 7);
        }
    });
}

#[test]
fn panic_recovery_skips_a_ticket_rearmed_inside_its_own_callback() {
    bounded(|| {
        for start in runtimes::ALL {
            let rt = start(1, 1).unwrap();
            let held = Held::new(&rt);
            let spawner = rt.spawner();
            let mut first = Box::pin(async move { spawner.spawn_wait(pending::<()>()).await });
            let repoll = Arc::new(Repoll(std::sync::Mutex::new(None)));
            let wake = Waker::from(repoll.clone());
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            let mut second = std::pin::pin!(rt.spawn_wait(pending::<()>()));
            let chosen = Arc::<Parent>::default();
            assert!(chosen.poll(second.as_mut()).is_pending());

            let (sent, received) = mpsc::channel();
            let spawner = rt.spawner();
            let replacement = Arc::<Parent>::default();
            let rearmed = replacement.clone();
            *repoll.0.lock().unwrap() = Some(Box::new(move || {
                let guard = spawner.spawn(pending::<()>()).unwrap();
                assert!(rearmed.poll(first.as_mut()).is_pending());
                sent.send((guard, first)).unwrap();
                panic!("rearmed");
            }));
            held.finish();
            let (guard, first) = received.recv_timeout(LIMIT).unwrap();
            eventually(|| replacement.wakes(), 0);
            eventually(|| chosen.wakes(), 1);
            drop(first);
            guard.abort();
            assert!(rt.block_on(guard).unwrap_err().is_cancelled());
        }
    });
}

/// Present core only: reenter the pinned wait line before its owner dispatches.
#[test]
fn pinned_reentry_can_cancel_before_the_owner_dispatches() {
    bounded(|| {
        for start in runtimes::ALL {
            let rt = start(1, 1).unwrap();
            let held = Held::new(&rt);
            let spawner = rt.spawner();
            let marker = Arc::new(());
            let captured = marker.clone();
            let polls = Arc::<AtomicUsize>::default();
            let called = polls.clone();
            let mut first = Box::pin(async move {
                spawner
                    .spawn_on_wait(0, async move {
                        drop(captured);
                        called.fetch_add(1, Ordering::SeqCst);
                    })
                    .await
            });
            let repoll = Arc::new(Repoll(std::sync::Mutex::new(None)));
            let wake = Waker::from(repoll.clone());
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            let spawner = rt.spawner();
            let mut second = std::pin::pin!(spawner.spawn_on_wait(0, async { 73 }));
            let later = Arc::<Parent>::default();
            assert!(later.poll(second.as_mut()).is_pending());

            let (sent, delivered) = mpsc::channel();
            let replacement = Arc::<Parent>::default();
            let registered = replacement.clone();
            *repoll.0.lock().unwrap() = Some(Box::new(move || {
                let Poll::Ready(Ok(task)) = registered.poll(first.as_mut()) else {
                    panic!("the returned credit must admit the pinned job");
                };
                task.abort();
                sent.send(task).unwrap();
            }));
            held.finish();
            let task = delivered.recv_timeout(LIMIT).unwrap();
            assert!(rt.block_on(task).unwrap_err().is_cancelled());
            assert_eq!(Arc::strong_count(&marker), 1);
            assert_eq!(polls.load(Ordering::SeqCst), 0);
            eventually(|| replacement.wakes(), 0);
            eventually(|| later.wakes(), 1);
            let successor = rt.block_on(second).unwrap();
            assert_eq!(rt.block_on(successor).unwrap(), 73);
        }
    });
}

#[test]
fn busy_abort_and_stale_wakes_preserve_the_result_and_refilled_inbox() {
    ready_with_abort(false);
    ready_with_abort(true);
}

fn ready_with_abort(during_refill: bool) {
    bounded(move || {
        for start in runtimes::DEFAULT_DRIVER {
            let rt = start(1, 1).unwrap();
            let spawner = rt.spawner();
            let result = Arc::new(());
            let token = result.clone();
            let (started, running) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let body = std::future::poll_fn(move |cx| {
                started.send(cx.waker().clone()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
                Poll::Ready(token.clone())
            });
            let mut old = spawner.spawn(body).unwrap();
            let stale = running.recv_timeout(LIMIT).unwrap();
            let abort = old.abort_handle();
            let parent = Arc::<Parent>::default();
            assert!(parent.poll(Pin::new(&mut old)).is_pending());

            let owner = spawner.clone();
            let inside = stale.clone();
            let (entered, active) = mpsc::channel();
            let (sent, delivered) = mpsc::channel();
            let action = move || {
                let next = owner
                    .spawn(async move {
                        entered.send(()).unwrap();
                        pending::<()>().await;
                    })
                    .unwrap();
                // The cell is occupied again. The previous poll has
                // published its result, but it has not returned yet.
                inside.wake_by_ref();
                inside.wake();
                if during_refill {
                    // An abort of the finished task must not reach the new one.
                    old.abort_handle().abort();
                }
                let Poll::Ready(output) = parent.poll(Pin::new(&mut old)) else {
                    panic!("the result comes before the wake");
                };
                sent.send((output, next)).unwrap();
            };
            let repoll = Repoll(std::sync::Mutex::new(Some(Box::new(action))));
            let wake = Waker::from(Arc::new(repoll));
            let mut waiting = std::pin::pin!(spawner.spawn_wait(pending::<()>()));
            assert!(waiting
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());

            if !during_refill {
                abort.abort();
            }
            release.send(()).unwrap();
            let (output, next) = delivered.recv_timeout(LIMIT).unwrap();
            let output = output.unwrap();
            assert!(Arc::ptr_eq(&result, &output));
            active.recv_timeout(LIMIT).unwrap();
            stale.wake_by_ref();
            abort.abort();
            stale.wake();
            let rejected = spawner.spawn(async {}).unwrap_err();
            assert_eq!(rejected.kind(), SpawnErrorKind::Full);
            next.abort();
            assert!(rt.block_on(next).unwrap_err().is_cancelled());
        }
    });
}

#[test]
fn busy_abort_and_stale_wakes_during_failed_cleanup() {
    use std::cell::Cell;

    // A panic payload need only be Send. Only the JoinError wrapper is Sync.
    #[derive(Debug)]
    struct Token(Cell<usize>, Arc<AtomicUsize>);
    impl Drop for Token {
        fn drop(&mut self) {
            self.1.fetch_add(self.0.get(), Ordering::SeqCst);
        }
    }

    struct Body {
        started: mpsc::Sender<Waker>,
        gate: mpsc::Receiver<()>,
        disposed: Arc<AtomicUsize>,
        fail_poll: bool,
        cancel: bool,
    }
    impl Future for Body {
        type Output = Token;
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Token> {
            self.started.send(cx.waker().clone()).unwrap();
            self.gate.recv_timeout(LIMIT).unwrap();
            if self.cancel {
                return Poll::Pending;
            }
            let value = Token(Cell::new(1), self.disposed.clone());
            if self.fail_poll {
                std::panic::panic_any(value);
            }
            Poll::Ready(value)
        }
    }
    impl Drop for Body {
        fn drop(&mut self) {
            std::panic::panic_any(Token(Cell::new(2), self.disposed.clone()));
        }
    }

    #[derive(Clone, Copy)]
    enum Observation {
        Join,
        Before,
        After,
    }

    let exercise = |when| {
        for (fail_poll, cancel) in [(false, false), (true, false), (false, true)] {
            let rt = runtimes::new(1, 1).unwrap();
            let (started, running) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let disposed = Arc::new(AtomicUsize::new(0));
            let body = Body {
                started,
                gate,
                disposed: disposed.clone(),
                fail_poll,
                cancel,
            };
            let mut old = rt.spawn(body).unwrap();
            let stale = running.recv_timeout(LIMIT).unwrap();
            if cancel {
                old.abort();
            }
            let owner = rt.spawner();
            let parent = Arc::<Parent>::default();
            assert!(parent.poll(Pin::new(&mut old)).is_pending());
            let mask = disposed.clone();
            let (send, recv) = mpsc::channel();
            let action = move || {
                let next = owner.spawn(async { 19 }).unwrap();
                old.abort_handle().abort();
                stale.wake();
                assert_eq!(mask.load(Ordering::SeqCst), 0);
                let reply = if matches!(when, Observation::Before) {
                    drop(old);
                    None
                } else {
                    Some(old)
                };
                send.send((reply, next)).unwrap();
            };
            let repoll = Repoll(std::sync::Mutex::new(Some(Box::new(action))));
            let wake = Waker::from(Arc::new(repoll));
            let mut waiting = std::pin::pin!(rt.spawn_wait(pending::<()>()));
            assert!(waiting
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            release.send(()).unwrap();
            let (old, next) = recv.recv_timeout(LIMIT).unwrap();
            // The single worker disposes of the rest before it polls the next
            // one, so that cannot race the checks below.
            assert_eq!(rt.block_on(next).unwrap(), 19);
            assert_eq!(parent.wakes(), 1);
            let total = if cancel { 2 } else { 3 };
            if let Some(done) = old {
                let primary = if fail_poll { 1 } else { 2 };
                assert_eq!(disposed.load(Ordering::SeqCst), total - primary);
                if matches!(when, Observation::After) {
                    drop(done);
                } else {
                    let error = rt.block_on(done).unwrap_err();
                    assert!(error.is_panic() && !error.is_cancelled());
                    let payload = error.try_into_panic().unwrap();
                    let retained = payload.downcast::<Token>().unwrap();
                    assert_eq!(retained.0.get(), primary);
                    drop(retained);
                }
            }
            assert_eq!(disposed.load(Ordering::SeqCst), total);
        }
    };
    for when in [Observation::Join, Observation::Before, Observation::After] {
        bounded(move || exercise(when));
    }
}

#[test]
fn busy_abort_and_stale_wakes_across_detached_relay_delivery() {
    bounded(|| {
        let rt = runtimes::new(1, 1).unwrap();
        for (compact, before) in [(false, false), (false, true), (true, false), (true, true)] {
            let (started, running) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let (send, disposed) = mpsc::channel();
            let mut old = rt
                .spawn(std::future::poll_fn(move |cx| {
                    started.send(cx.waker().clone()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                    Poll::Ready(Bomb(send.clone()))
                }))
                .unwrap();
            let stale = running.recv_timeout(LIMIT).unwrap();
            let parent = Arc::<Parent>::default();
            assert!(parent.poll(Pin::new(&mut old)).is_pending());
            let direct = old.abort_handle();
            let abort = if compact {
                old.compact_abort_handle()
            } else {
                old.abort_handle()
            };
            let retained = if before {
                old.detach();
                assert_eq!(Arc::strong_count(&parent), 1);
                abort.abort();
                direct.abort();
                None
            } else {
                Some(old)
            };
            release.send(()).unwrap();
            let next = rt.block_on(rt.spawn_wait(async { thread::current().id() }));
            let owner = rt.block_on(next.unwrap()).unwrap();
            if let Some(done) = retained {
                assert!(disposed.try_recv().is_err());
                done.detach();
            }
            let caller = thread::current().id();
            let expected = if before { owner } else { caller };
            assert_eq!(disposed.recv_timeout(LIMIT).unwrap(), expected);
            eventually(|| parent.wakes(), usize::from(!before));
            assert_eq!(Arc::strong_count(&parent), 1);

            let replacement = rt.spawn(pending::<()>()).unwrap();
            stale.wake();
            direct.abort();
            abort.abort();
            let rejected = rt.spawn(async {}).unwrap_err();
            assert_eq!(rejected.kind(), SpawnErrorKind::Full);
            replacement.abort();
            assert!(rt.block_on(replacement).unwrap_err().is_cancelled());
            assert_eq!(disposed.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        }
    });
}

#[test]
fn busy_abort_and_stale_wakes_from_retiring_a_join_observer() {
    struct Retire {
        called: Arc<Parent>,
        abort: ritsu::runtime::AbortHandle,
        release: mpsc::Sender<()>,
    }
    impl Wake for Retire {
        fn wake(self: Arc<Self>) {
            self.called.clone().wake();
        }
    }
    impl Drop for Retire {
        fn drop(&mut self) {
            // This takes the very same receipt lock. Publication may
            // race the rest of the replacement poll after the gate opens.
            self.abort.abort();
            self.release.send(()).unwrap();
            panic!("retiring the replaced observer");
        }
    }

    bounded(|| {
        let rt = runtimes::new(1, 1).unwrap();
        for compact in [false, true] {
            let (started, running) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let mut task = rt
                .spawn(std::future::poll_fn(move |cx| {
                    started.send(cx.waker().clone()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                    Poll::<()>::Pending
                }))
                .unwrap();
            let stale = running.recv_timeout(LIMIT).unwrap();
            let abort = if compact {
                task.compact_abort_handle()
            } else {
                task.abort_handle()
            };
            let retired = Arc::<Parent>::default();
            let first = Waker::from(Arc::new(Retire {
                called: retired.clone(),
                abort,
                release,
            }));
            let mut cx = Context::from_waker(&first);
            assert!(Pin::new(&mut task).poll(&mut cx).is_pending());
            assert!(Pin::new(&mut task).poll(&mut cx).is_pending());
            drop(first);

            let second = Arc::<Parent>::default();
            assert!(second.poll(Pin::new(&mut task)).is_pending());
            let next = rt.block_on(rt.spawn_wait(async {})).unwrap();
            rt.block_on(next).unwrap();
            stale.wake();
            eventually(|| retired.wakes(), 0);
            eventually(|| second.wakes(), 1);
            assert_eq!(Arc::strong_count(&second), 1);
            assert!(rt.block_on(task).unwrap_err().is_cancelled());
        }
    });
}

// Exercise shutdown of every admission line, not just the general one.
#[test]
fn graceful_close_attempts_every_detached_observer_despite_reentrant_withdrawal() {
    bounded(|| {
        let rt = runtimes::new(2, 1).unwrap();
        let held = [(); 2].map(|()| rt.spawn(pending::<()>()).unwrap());
        let marker = Arc::new(());
        let mut batches = Vec::new();
        for lane in [None, Some(0), Some(1)] {
            let wait = || {
                let spawner = rt.spawner();
                let payload = job(&marker);
                Box::pin(async move {
                    let attempt = match lane {
                        Some(id) => spawner.spawn_on_wait(id, payload).await,
                        None => spawner.spawn_wait(payload).await,
                    };
                    let error = attempt.unwrap_err();
                    assert!(error.is_closed());
                    error.into_inner().await
                })
            };
            let mut first = wait();
            let mut removed = wait();
            let mut last = wait();
            let retire = Arc::new(Repoll(std::sync::Mutex::new(None)));
            let wake = Waker::from(retire.clone());
            let withdrawn = Arc::<Parent>::default();
            let tail = Arc::<Parent>::default();
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            assert!(withdrawn.poll(removed.as_mut()).is_pending());
            assert!(tail.poll(last.as_mut()).is_pending());
            *retire.0.lock().unwrap() = Some(Box::new(move || {
                // The batch of the shutdown can already own this registration.
                // Cancelling now must not skip the next callback.
                drop(removed);
                panic!("shutdown callback after withdrawal");
            }));
            batches.push((first, last, withdrawn, tail));
        }

        rt.shutdown_graceful(Duration::ZERO, LIMIT).unwrap();
        eventually(|| Arc::strong_count(&marker), 7);
        for (first, last, withdrawn, tail) in batches {
            // A task that ends at the same time wakes the first one alone.
            assert!(withdrawn.wakes() <= 1);
            eventually(|| tail.wakes(), 1);
            for request in [first, last] {
                let Token(value) = LocalExecutor::new().run_until(request);
                assert!(Arc::ptr_eq(&value, &marker));
            }
        }
        assert_eq!(Arc::strong_count(&marker), 1);
        drop(held);
    });
}

#[test]
fn failed_release_observes_the_latest_binding_inside_its_ticket_limit() {
    bounded(|| {
        for (pinned, keep) in [(false, false), (false, true), (true, false), (true, true)] {
            let rt = runtimes::new(1, 1).unwrap();
            let held = Held::new(&rt);
            let wait = || {
                let spawner = rt.spawner();
                Box::pin(async move {
                    if pinned {
                        spawner.spawn_on_wait(0, pending::<()>()).await
                    } else {
                        spawner.spawn_wait(pending::<()>()).await
                    }
                })
            };
            let mut first = wait();
            let mut next = wait();
            let mut late = wait();
            let callback = Arc::new(Repoll(std::sync::Mutex::new(None)));
            let wake = Waker::from(callback.clone());
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            let stale = Arc::<Parent>::default();
            assert!(stale.poll(next.as_mut()).is_pending());

            let spawner = rt.spawner();
            let (send, receive) = mpsc::channel();
            *callback.0.lock().unwrap() = Some(Box::new(move || {
                // Force both rechecks to fail. One keeps its existing
                // ticket and the other is outside the release snapshot.
                let guard = spawner.spawn(pending::<()>()).unwrap();
                let current = Arc::<Parent>::default();
                let newcomer = Arc::<Parent>::default();
                assert!(current.poll(next.as_mut()).is_pending());
                assert!(newcomer.poll(late.as_mut()).is_pending());
                let retained = keep.then_some(next);
                let batch = (guard, retained, late, current, newcomer);
                send.send(batch).unwrap();
                panic!("select the next observer after reentry");
            }));
            held.finish();
            let (guard, retained, late, current, newcomer) = receive.recv_timeout(LIMIT).unwrap();
            eventually(|| stale.wakes(), 0);
            assert_eq!(Arc::strong_count(&stale), 1);
            eventually(|| current.wakes(), usize::from(keep));
            eventually(|| newcomer.wakes(), 0);
            drop(retained);
            eventually(|| newcomer.wakes(), usize::from(keep));
            drop((first, late));
            guard.abort();
            assert!(rt.block_on(guard).unwrap_err().is_cancelled());
        }
    });
}

/// Present core only: it counts the places of one worker. See
/// tests/task_properties.rs for the end of queued tasks on either core.
#[test]
fn shutdown_retires_sparse_admission_slots_after_steal_and_reuse() {
    struct Receipt {
        id: usize,
        drops: Arc<AtomicUsize>,
        marker: Arc<()>,
        spawner: ritsu::runtime::Spawner,
        counts: mpsc::Sender<Option<usize>>,
    }
    impl Drop for Receipt {
        fn drop(&mut self) {
            let _ = self.counts.send(self.spawner.outstanding_on(0));
            self.drops.fetch_add(1, Ordering::SeqCst);
            if self.id != 0 {
                std::panic::panic_any((self.id, self.marker.clone()));
            }
        }
    }

    bounded(|| {
        let rt = runtimes::with_work_stealing(2, 9).unwrap();
        let spawner = rt.spawner();
        let hold = |id| {
            let (started, wait) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let task = spawner
                .spawn_on(id, async move {
                    started.send(thread::current().id()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                })
                .unwrap();
            (release, task, wait.recv_timeout(LIMIT).unwrap())
        };
        let (resume, owner, _) = hold(0);
        let (release, thief, destination) = hold(1);
        let polls = Arc::new(AtomicUsize::new(0));
        let (counts, during) = mpsc::channel();
        let enqueue = |id| {
            let drops = Arc::new(AtomicUsize::new(0));
            let marker = Arc::new(());
            let receipt = Receipt {
                id,
                drops: drops.clone(),
                marker: marker.clone(),
                spawner: spawner.clone(),
                counts: counts.clone(),
            };
            let seen = polls.clone();
            let mut task = spawner
                .spawn_on(0, async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    drop(receipt);
                })
                .unwrap();
            let parent = Arc::<Parent>::default();
            if id != 1 {
                assert!(parent.poll(Pin::new(&mut task)).is_pending());
            }
            if id == 2 {
                task.abort();
            }
            let retained = match id {
                4 => None,
                5 => {
                    task.detach();
                    None
                }
                6 => {
                    let abort = task.compact_abort_handle();
                    task.detach();
                    abort.abort();
                    None
                }
                _ => Some(task),
            };
            (id, retained, drops, parent, marker)
        };
        let movable = || {
            spawner
                .spawn_preferred(0, async { thread::current().id() })
                .unwrap()
        };
        let mut pinned = vec![enqueue(1)];
        let left = movable();
        pinned.push(enqueue(0));
        let right = movable();
        pinned.push(enqueue(2));
        pinned.push(enqueue(4));
        pinned.push(enqueue(5));
        pinned.push(enqueue(6));
        release.send(()).unwrap();
        let ex = LocalExecutor::new();
        ex.run_until(thief).unwrap();
        for task in [left, right] {
            assert_eq!(ex.run_until(task).unwrap(), destination);
        }
        // Reuse one of the two interior holes. Queue order now differs
        // from the order of values in the backing vector.
        pinned.push(enqueue(3));
        let occupied = [(); 9].map(|()| spawner.spawn_on(1, pending::<()>()).unwrap());
        let audit = spawner.clone();
        thread::scope(|scope| {
            scope.spawn(move || {
                // The second lane cannot admit a tenth job. Its
                // rejection confirms closure before the owner resumes.
                let request = spawner.spawn_on_wait(1, pending::<()>());
                let error = LocalExecutor::new().run_until(request).unwrap_err();
                assert!(error.is_closed());
                resume.send(()).unwrap();
            });
            rt.shutdown();
        });
        ex.run_until(owner).unwrap();
        drop(occupied);
        drop(counts);
        // The callback sees its own charge. The next query drains the
        // return posted after this callback, even when it panicked.
        for remaining in (1..=pinned.len()).rev() {
            assert_eq!(during.try_recv(), Ok(Some(remaining)));
        }
        assert_eq!(during.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(audit.outstanding_on(0), Some(0));
        assert_eq!(polls.load(Ordering::SeqCst), 0);
        for (id, task, drops, parent, marker) in pinned {
            assert_eq!(drops.load(Ordering::SeqCst), 1);
            eventually(|| parent.wakes(), usize::from(id != 1 && task.is_some()));
            assert_eq!(Arc::strong_count(&parent), 1);
            if let Some(task) = task {
                let error = ex.run_until(task).unwrap_err();
                if id == 0 {
                    assert!(error.is_cancelled());
                } else {
                    let panic = error.into_panic().downcast::<(usize, Arc<()>)>().unwrap();
                    assert_eq!(panic.0, id);
                    assert!(Arc::ptr_eq(&panic.1, &marker));
                }
            } else {
                assert!((4..=6).contains(&id));
            }
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    });
}

#[test]
fn cancelled_group_admission_can_refill_before_the_forwarded_retry() {
    struct Refill {
        pool: ritsu::runtime::Spawner,
        replacement: mpsc::Sender<ritsu::runtime::RemoteTask<()>>,
    }
    impl Future for Refill {
        type Output = ();
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
            panic!("cancelled submission was polled");
        }
    }
    impl Drop for Refill {
        fn drop(&mut self) {
            let task = self.pool.spawn(pending()).unwrap();
            self.replacement.send(task).unwrap();
        }
    }

    bounded(|| {
        let rt = runtimes::new(1, 2).unwrap();
        let mut group = rt.group();
        group.spawn(pending::<()>()).unwrap();
        let held = Held::new(&rt);
        let selected = Arc::<Parent>::default();
        let successor = Arc::<Parent>::default();
        let marker = Arc::new(());
        let mut next = std::pin::pin!(rt.spawn_wait(job(&marker)));
        let (replacement, admitted) = mpsc::channel();
        {
            let refill = Refill {
                pool: rt.spawner(),
                replacement,
            };
            let mut wait = std::pin::pin!(group.spawn_wait(refill));
            assert!(selected.poll(wait.as_mut()).is_pending());
            assert!(successor.poll(next.as_mut()).is_pending());
            held.finish();
            eventually(|| (selected.wakes(), successor.wakes()), (1, 0));
        }
        let replacement = admitted.recv_timeout(LIMIT).unwrap();
        assert_eq!(group.len(), 1);
        eventually(|| (selected.wakes(), successor.wakes()), (1, 1));
        // The forwarded notification is an opportunity to scan. The
        // cancelled future's destructor has already occupied that slot.
        assert!(successor.poll(next.as_mut()).is_pending());
        assert_eq!(Arc::strong_count(&marker), 2);
        replacement.abort();
        assert!(rt.block_on(replacement).unwrap_err().is_cancelled());
        eventually(|| (selected.wakes(), successor.wakes()), (1, 2));
        let Poll::Ready(Ok(handle)) = successor.poll(next.as_mut()) else {
            panic!("successor did not reuse returned capacity");
        };
        drop(rt.block_on(handle).unwrap());
        assert_eq!(Arc::strong_count(&marker), 1);
        group.abort_all();
        let result = rt.block_on(group.join_next()).unwrap();
        assert!(result.unwrap_err().is_cancelled());
        assert!(group.is_empty());
    });
}

#[test]
fn busy_abort_and_stale_wakes_consume_join_inside_publication() {
    bounded(|| {
        for start in runtimes::DEFAULT_DRIVER {
            let rt = start(1, 1).unwrap();
            let spawner = rt.spawner();
            let (started, running) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let mut task = spawner
                .spawn(std::future::poll_fn(move |cx| {
                    started.send(cx.waker().clone()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                    Poll::Ready(37)
                }))
                .unwrap();
            let stale = running.recv_timeout(LIMIT).unwrap();
            let abort = task.abort_handle();
            abort.abort();
            let callback = Arc::new(Repoll(std::sync::Mutex::new(None)));
            let wake = Waker::from(callback.clone());
            assert!(Pin::new(&mut task)
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
            let (send, returned) = mpsc::channel();
            let owner = spawner.clone();
            *callback.0.lock().unwrap() = Some(Box::new(move || {
                // The old poll still owns the worker stack. Both the
                // receipt lock and the admission credit must be available.
                let next = owner.spawn(pending::<()>()).unwrap();
                let observer = Arc::<Parent>::default();
                let Poll::Ready(Ok(value)) = observer.poll(Pin::new(&mut task)) else {
                    panic!("old result missing inside its publication callback");
                };
                stale.wake_by_ref();
                abort.abort();
                stale.wake();
                send.send((value, next)).unwrap();
            }));
            release.send(()).unwrap();
            let (value, next) = returned.recv_timeout(LIMIT).unwrap();
            assert_eq!(value, 37);
            let rejected = spawner.spawn(async {}).unwrap_err();
            assert_eq!(rejected.kind(), SpawnErrorKind::Full);
            next.abort();
            assert!(rt.block_on(next).unwrap_err().is_cancelled());
        }
    });
}

#[test]
fn failed_release_observes_each_rearmed_ticket_once_in_order() {
    bounded(|| {
        for pinned in [false, true] {
            let rt = runtimes::new(1, 1).unwrap();
            let held = Held::new(&rt);
            let wait = || {
                let spawner = rt.spawner();
                Box::pin(async move {
                    if pinned {
                        spawner.spawn_on_wait(0, pending::<()>()).await
                    } else {
                        spawner.spawn_wait(pending::<()>()).await
                    }
                })
            };
            let (sent, received) = mpsc::channel();
            for id in 0..3 {
                let mut task = wait();
                let callback = Arc::new(Repoll(std::sync::Mutex::new(None)));
                let wake = Waker::from(callback.clone());
                assert!(task
                    .as_mut()
                    .poll(&mut Context::from_waker(&wake))
                    .is_pending());
                let owner = rt.spawner();
                let report = sent.clone();
                *callback.0.lock().unwrap() = Some(Box::new(move || {
                    // The first callback occupies the lane. Each failed
                    // callback reuses its original ticket before unwinding.
                    let guard = (id == 0).then(|| owner.spawn(pending::<()>()).unwrap());
                    let current = Arc::<Parent>::default();
                    assert!(current.poll(task.as_mut()).is_pending());
                    report.send((id, guard, task, current)).unwrap();
                    panic!("retry the next original ticket");
                }));
            }
            drop(sent);
            let mut last = wait();
            let parent = Arc::<Parent>::default();
            assert!(parent.poll(last.as_mut()).is_pending());
            held.finish();
            eventually(|| parent.wakes(), 1);
            let mut rearmed = Vec::new();
            let mut active = None;
            for expected in 0..3 {
                let (id, guard, task, current) = received.recv_timeout(LIMIT).unwrap();
                assert_eq!(id, expected);
                assert_eq!(guard.is_some(), id == 0);
                active = active.or(guard);
                eventually(|| current.wakes(), 0);
                rearmed.push((task, current));
            }
            // Dropping each selected waiter forwards exactly one signal.
            drop(last);
            for (task, current) in rearmed {
                eventually(|| current.wakes(), 1);
                drop(task);
            }
            let guard = active.unwrap();
            guard.abort();
            assert!(rt.block_on(guard).unwrap_err().is_cancelled());
        }
    });
}

/// Present core only: a burst must refill both the general and the pinned line.
#[test]
fn repeated_return_bursts_refill_both_lines_without_releasing_the_survivor() {
    bounded(|| {
        for start in runtimes::both() {
            let rt = start(1, 3).unwrap();
            let spawner = rt.spawner();
            let survivor = spawner.spawn_on(0, pending::<()>()).unwrap();
            for _ in 0..3 {
                let held = Held::new(&rt);
                let victim = spawner.spawn_on(0, pending::<()>()).unwrap();
                let stale = victim.abort_handle();
                let any = Arc::<Parent>::default();
                let fixed = Arc::<Parent>::default();
                let mut general = std::pin::pin!(spawner.spawn_wait(pending::<()>()));
                let mut pinned = std::pin::pin!(spawner.spawn_on_wait(0, pending::<()>()));
                assert!(any.poll(general.as_mut()).is_pending());
                assert!(fixed.poll(pinned.as_mut()).is_pending());

                // Let both reservations return before either waiter scans.
                victim.abort();
                held.finish();
                assert!(rt.block_on(victim).unwrap_err().is_cancelled());
                eventually(|| (any.wakes(), fixed.wakes()), (1, 1));
                let Poll::Ready(Ok(first)) = any.poll(general.as_mut()) else {
                    panic!("missing returned slot");
                };
                let Poll::Ready(Ok(second)) = fixed.poll(pinned.as_mut()) else {
                    panic!("missing second returned slot");
                };
                stale.abort();
                assert_eq!(spawner.outstanding_on(0), Some(3));
                let rejected = spawner.spawn_on(0, pending::<()>()).unwrap_err();
                assert!(rejected.is_full());
                first.abort();
                second.abort();
                assert!(rt.block_on(first).unwrap_err().is_cancelled());
                assert!(rt.block_on(second).unwrap_err().is_cancelled());
                assert_eq!(spawner.outstanding_on(0), Some(1));
            }
            survivor.abort();
            assert!(rt.block_on(survivor).unwrap_err().is_cancelled());
            assert_eq!(spawner.outstanding_on(0), Some(0));
        }
    });
}

/// Present core only: a worker has a capacity of its own, and a steal frees a place there.
#[test]
fn repeated_returns_route_both_saturated_thieves_to_the_blocked_owner() {
    bounded(|| {
        let rt = runtimes::with_work_stealing(3, 3).unwrap();
        let spawner = rt.spawner();
        let (started, wait) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let owner = spawner
            .spawn_on(0, async move {
                started.send(()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
            })
            .unwrap();
        wait.recv_timeout(LIMIT).unwrap();

        let mut survivors = Vec::new();
        let mut victims = Vec::new();
        for worker in [1, 2] {
            for _ in 0..2 {
                survivors.push(spawner.spawn_on(worker, pending::<()>()).unwrap());
            }
            let (ready, id) = mpsc::channel();
            let victim = spawner
                .spawn_on(worker, async move {
                    ready.send(thread::current().id()).unwrap();
                    pending::<()>().await;
                })
                .unwrap();
            victims.push((id.recv_timeout(LIMIT).unwrap(), victim));
        }

        // Neither thief can start a queued job until its own credit
        // returns. The other thief remains full throughout that turn.
        for round in 0..4 {
            let (ready, claims) = mpsc::channel();
            let mut queued = [0, 1].map(|index| {
                let ready = ready.clone();
                Some(
                    spawner
                        .spawn_preferred(0, async move {
                            ready.send((index, thread::current().id())).unwrap();
                            pending::<()>().await;
                        })
                        .unwrap(),
                )
            });
            assert_eq!(spawner.outstanding_on(0), Some(3));
            for turn in 0..2 {
                let lane = (round + turn) % 2;
                let (expected, victim) = &mut victims[lane];
                let stale = victim.abort_handle();
                stale.abort();
                let (index, actual) = claims.recv_timeout(LIMIT).unwrap();
                assert_eq!(actual, *expected);
                let next = queued[index].take().unwrap();
                let old = std::mem::replace(victim, next);
                assert!(rt.block_on(old).unwrap_err().is_cancelled());
                stale.abort();
                assert_eq!(spawner.outstanding_on(0), Some(2 - turn));
                assert_eq!(spawner.outstanding_on(lane + 1), Some(3));
            }
        }
        resume.send(()).unwrap();
        rt.block_on(owner).unwrap();
        for task in survivors
            .into_iter()
            .chain(victims.into_iter().map(|x| x.1))
        {
            task.abort();
            assert!(rt.block_on(task).unwrap_err().is_cancelled());
        }
        for worker in 0..3 {
            assert_eq!(spawner.outstanding_on(worker), Some(0));
        }
    });
}

/// Stands still until the sender is dropped.
struct Stops(mpsc::Sender<()>, std::sync::Mutex<mpsc::Receiver<()>>);
impl Wake for Stops {
    fn wake(self: Arc<Self>) {
        self.0.send(()).unwrap();
        let _ = self.1.lock().unwrap().recv();
    }
}

#[test]
fn a_waiter_whose_waker_blocks_does_not_hold_up_the_result_that_freed_the_slot() {
    for start in runtimes::both() {
        bounded(move || {
            let rt = start(1, 1).unwrap();
            let (go, gone) = mpsc::channel::<()>();
            let task = rt
                .spawn(async move {
                    let _ = gone.recv();
                    7
                })
                .unwrap();
            let mut waiter = std::pin::pin!(rt.spawn_wait(async {}));
            let (called, calls) = mpsc::channel();
            let (open, gate) = mpsc::channel::<()>();
            let waker = Waker::from(Arc::new(Stops(called, gate.into())));
            assert!(waiter
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            drop(go);
            calls.recv().unwrap();
            // The waker stands still now, and does until `open` is dropped.
            let (done, result) = mpsc::channel();
            let join = thread::spawn(move || {
                done.send(LocalExecutor::new().run_until(task).unwrap())
                    .unwrap()
            });
            let result = result.recv_timeout(Duration::from_secs(5));
            drop(open);
            join.join().unwrap();
            assert_eq!(result, Ok(7));
        });
    }
}

#[test]
fn whoever_has_the_result_can_use_the_slot() {
    for start in runtimes::both() {
        bounded(move || {
            let rt = start(1, 1).unwrap();
            LocalExecutor::new().run_until(async {
                for i in 0..2_000 {
                    // The runtime is full with one task.
                    let task = rt.spawn(async move { i }).expect("the slot is free again");
                    assert_eq!(task.await, Ok(i));
                }
            });
        });
    }
}
