//! The scheduler with threads of the operating system.
use ritsu_core_proto::{
    local::spawn_local,
    runtime::{block_on, Builder, Runtime, Spawner},
    scope::{Limits, Scope},
    task::JoinError,
};
use std::{
    collections::HashSet,
    future::{pending, poll_fn, Future},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        mpsc, Arc,
    },
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(30);

fn runtime(workers: usize) -> Runtime {
    Builder::new(workers).build().unwrap()
}

async fn yield_now() {
    let mut first = true;
    poll_fn(|context| {
        if std::mem::take(&mut first) {
            context.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(())
    })
    .await
}

/// Fails instead of hanging.
fn within<T: Send + 'static>(test: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = mpsc::channel();
    let thread = thread::spawn(move || done.send(test()));
    let result = result.recv_timeout(LIMIT);
    if result.is_err() && thread.is_finished() {
        thread.join().unwrap().unwrap();
    }
    result.expect("the test did not end")
}

struct Count(Arc<AtomicUsize>);
impl Drop for Count {
    fn drop(&mut self) {
        self.0.fetch_add(1, SeqCst);
    }
}

#[test]
fn many_tasks_from_inside_and_outside() {
    // Miri charges instructions to virtual time. Give each worker count its own limit.
    for workers in [1, 2, 4] {
        within(move || {
            let runtime = runtime(workers);
            let handles: Vec<_> = (0..if cfg!(miri) { 5 } else { 100usize })
                .map(|id| {
                    runtime.spawn(async move {
                        let spawner = Spawner::current().unwrap();
                        let children: Vec<_> = (0..20)
                            .map(|child| {
                                spawner.spawn(async move {
                                    yield_now().await;
                                    child
                                })
                            })
                            .collect();
                        let mut sum = 0;
                        for child in children {
                            sum += child.await.unwrap();
                        }
                        (id, sum)
                    })
                })
                .collect();
            block_on(async {
                for (id, handle) in handles.into_iter().enumerate() {
                    assert_eq!(handle.await.unwrap(), (id, 190));
                }
            });
            runtime.shutdown(LIMIT).unwrap();
        });
    }
}

#[test]
fn a_started_task_leaves_a_blocked_worker() {
    within(|| {
        let runtime = runtime(2);
        let (blocked, release) = mpsc::channel::<()>();
        let turns = Arc::new(AtomicUsize::new(0));
        let count = turns.clone();
        // Both start on one worker and run in turn there.
        let parent = runtime.spawn(async move {
            let spawner = Spawner::current().unwrap();
            let neighbour = spawner.spawn(async move {
                loop {
                    count.fetch_add(1, SeqCst);
                    yield_now().await;
                }
            });
            yield_now().await;
            release.recv().unwrap();
            drop(neighbour);
        });
        let mut before = 0;
        for _ in 0..5 {
            while turns.load(SeqCst) <= before {
                thread::sleep(Duration::from_millis(1));
            }
            before = turns.load(SeqCst) + 100;
        }
        blocked.send(()).unwrap();
        block_on(parent).unwrap();
    });
}

#[test]
fn a_task_queued_during_a_long_poll_is_rescued() {
    within(|| {
        let runtime = runtime(2);
        let parent = runtime.spawn(async {
            let (done, wait) = mpsc::channel();
            // The only task in the queue, so nobody is called for it.
            let child = Spawner::current()
                .unwrap()
                .spawn(async move { done.send(()) });
            wait.recv().unwrap();
            child.await.unwrap().unwrap();
        });
        block_on(parent).unwrap();
    });
}

#[test]
fn a_nested_block_on_keeps_the_tasks_going() {
    within(|| {
        let runtime = runtime(2);
        let value = block_on(runtime.spawn(async {
            let spawner = Spawner::current().unwrap();
            block_on(async { spawner.spawn(async { 5 }).await.unwrap() })
        }));
        assert_eq!(value.unwrap(), 5);
    });
}

#[test]
fn a_waker_can_fire_while_and_after_its_executor_is_dropped() {
    within(|| {
        for _ in 0..if cfg!(miri) { 2 } else { 16 } {
            let runtime = runtime(1);
            let (tx, rx) = mpsc::channel();
            let drops = Arc::new(AtomicUsize::new(0));
            let guard = Count(drops.clone());
            let task = runtime.spawn(async move {
                spawn_local(poll_fn(move |cx| {
                    let _ = &guard;
                    tx.send(cx.waker().clone()).unwrap();
                    Poll::<()>::Pending
                }))
                .detach();
                pending::<()>().await
            });
            let waker = rx.recv_timeout(LIMIT).unwrap();
            let start = std::sync::Barrier::new(2);
            thread::scope(|scope| {
                scope.spawn(|| {
                    start.wait();
                    waker.wake_by_ref();
                });
                start.wait();
                drop(runtime);
            });
            assert_eq!(drops.load(SeqCst), 1);
            waker.wake();
            assert_eq!(block_on(task), Err(JoinError::Cancelled));
        }
    });
}

#[test]
fn dropping_the_runtime_destroys_every_future_once() {
    for workers in [1, 3] {
        within(move || {
            let runtime = runtime(workers);
            let dropped = Arc::new(AtomicUsize::new(0));
            let mut handles = Vec::new();
            for id in 0..200 {
                let guard = Count(dropped.clone());
                let task = runtime.spawn(async move {
                    let _guard = guard;
                    if id % 3 == 0 {
                        // Woken all the time while the workers end.
                        loop {
                            yield_now().await;
                        }
                    }
                    pending::<()>().await
                });
                if id % 2 == 0 {
                    task.detach();
                } else {
                    handles.push(task);
                }
            }
            let spawner = runtime.spawner();
            drop(runtime);
            assert_eq!(dropped.load(SeqCst), 200);
            for handle in handles {
                assert!(matches!(block_on(handle), Err(JoinError::Cancelled)));
            }
            let late = spawner.spawn(pending::<()>());
            assert!(matches!(block_on(late), Err(JoinError::Closed)));
        });
    }
}

#[test]
fn a_stuck_worker_is_reported_and_its_tasks_still_end() {
    within(|| {
        let runtime = runtime(2);
        let (release, wait) = mpsc::channel::<()>();
        let (started, running) = mpsc::channel();
        let dropped = Arc::new(AtomicUsize::new(0));
        let guard = Count(dropped.clone());
        let stuck = runtime.spawn(async move {
            let _guard = guard;
            started.send(()).unwrap();
            wait.recv().unwrap();
            pending::<()>().await
        });
        running.recv().unwrap();
        let sleeping: Vec<_> = (0..10)
            .map(|_| {
                let guard = Count(dropped.clone());
                runtime.spawn(async move {
                    let _guard = guard;
                    pending::<()>().await
                })
            })
            .collect();
        // Long enough for the other worker to end, also in Miri.
        let limit = Duration::from_millis(if cfg!(miri) { 5000 } else { 300 });
        let error = runtime.shutdown(limit).unwrap_err();
        assert_eq!(error.workers.len(), 1);
        release.send(()).unwrap();
        assert!(matches!(block_on(stuck), Err(JoinError::Cancelled)));
        for task in sleeping {
            assert!(matches!(block_on(task), Err(JoinError::Cancelled)));
        }
        assert_eq!(dropped.load(SeqCst), 11);
    });
}

#[test]
fn a_panic_ends_one_task_only() {
    within(|| {
        let runtime = runtime(2);
        let bad = runtime.spawn(async { panic!("expected in this test") });
        assert!(matches!(
            block_on(bad),
            Err::<(), _>(JoinError::Panicked(_))
        ));
        assert_eq!(block_on(runtime.spawn(async { 3 })).unwrap(), 3);
    });
}

#[test]
fn wakes_from_other_threads_are_not_lost() {
    within(|| {
        let runtime = Builder::new(3).watch(None).build().unwrap();
        for _ in 0..if cfg!(miri) { 5 } else { 2000 } {
            let ready = Arc::new(AtomicBool::new(false));
            let (send, waker) = mpsc::channel();
            let flag = ready.clone();
            let task = runtime.spawn(poll_fn(move |context| {
                if flag.load(SeqCst) {
                    return Poll::Ready(());
                }
                send.send(context.waker().clone()).unwrap();
                Poll::Pending
            }));
            let waker: std::task::Waker = waker.recv().unwrap();
            ready.store(true, SeqCst);
            waker.wake();
            block_on(task).unwrap();
        }
    });
}

#[test]
fn a_runtime_dropped_by_its_own_task_ends() {
    within(|| {
        let runtime = runtime(2);
        let (send, receive) = mpsc::channel::<Runtime>();
        let spawner = runtime.spawner();
        let task = spawner.spawn(async move { drop(receive.recv().unwrap()) });
        send.send(runtime).unwrap();
        // The output exists before the worker notices the end.
        block_on(task).unwrap();
        while !matches!(block_on(spawner.spawn(async {})), Err(JoinError::Closed)) {}
    });
}

fn _is_send<T: Send>(_: T) {}
fn _handles_are_send(runtime: &Runtime) {
    fn future<F: Future + Send>(future: F) -> F {
        future
    }
    _is_send(future(runtime.spawn(async {})));
}

#[test]
fn a_local_future_is_dropped_on_its_worker() {
    struct Report(mpsc::Sender<thread::ThreadId>);
    impl Drop for Report {
        fn drop(&mut self) {
            self.0.send(thread::current().id()).unwrap();
        }
    }
    within(|| {
        let runtime = runtime(2);
        let (send, ids) = mpsc::channel();
        let parent = runtime.spawn(async move {
            let (guard, begun) = (Report(send.clone()), send);
            spawn_local(async move {
                let _guard = guard;
                begun.send(thread::current().id()).unwrap();
                pending::<()>().await
            })
            .detach();
        });
        block_on(parent).unwrap();
        let worker = ids.recv().unwrap();
        // From this thread, which is no worker.
        drop(runtime);
        assert_eq!(ids.recv().unwrap(), worker);
    });
}

/// The handle for that can leave the thread, unlike that of the task.
#[test]
fn a_local_task_aborted_from_another_thread_ends_on_its_worker() {
    struct Report(mpsc::Sender<thread::ThreadId>);
    impl Drop for Report {
        fn drop(&mut self) {
            self.0.send(thread::current().id()).unwrap();
        }
    }
    within(|| {
        let runtime = runtime(2);
        let (send, dropped) = mpsc::channel();
        let (begin, begun) = mpsc::channel();
        let (end, ended) = mpsc::channel();
        block_on(runtime.spawn(async move {
            spawn_local(async move {
                let guard = (Report(send), std::rc::Rc::new(()));
                let task = spawn_local(async move {
                    let _guard = guard;
                    pending::<()>().await
                });
                yield_now().await;
                begin
                    .send((thread::current().id(), task.abort_handle()))
                    .unwrap();
                end.send(task.await).unwrap();
            })
            .detach();
        }))
        .unwrap();
        let (worker, abort) = begun.recv().unwrap();
        assert_ne!(worker, thread::current().id());
        abort.abort();
        assert_eq!(ended.recv().unwrap(), Err(JoinError::Cancelled));
        assert_eq!(dropped.recv().unwrap(), worker);
        // Too late, so it does nothing.
        abort.abort();
        runtime.shutdown(LIMIT).unwrap();
        assert!(dropped.try_recv().is_err(), "destroyed once");
    });
}

#[test]
fn local_tasks_stay_on_their_worker() {
    within(|| {
        let runtime = runtime(3);
        // Miri needs half a minute for 20.
        let parents = if cfg!(miri) { 4 } else { 20 };
        let tasks: Vec<_> = (0..parents)
            .map(|_| {
                runtime.spawn(async {
                    let here = thread::current().id();
                    // The parent can move, so it waits for the children by a channel.
                    let (done, results) = mpsc::channel();
                    for _ in 0..5 {
                        let done = done.clone();
                        spawn_local(async move {
                            let shared = std::rc::Rc::new(std::cell::Cell::new(0));
                            let other = shared.clone();
                            let child = spawn_local(async move {
                                for _ in 0..10 {
                                    other.set(other.get() + 1);
                                    yield_now().await;
                                }
                                other
                            });
                            assert_eq!(child.await.unwrap().get(), 10);
                            assert_eq!(shared.get(), 10);
                            done.send(thread::current().id()).unwrap();
                        })
                        .detach();
                    }
                    drop(done);
                    let mut count = 0;
                    loop {
                        match results.try_recv() {
                            Ok(thread) => {
                                assert_eq!(thread, here);
                                count += 1;
                            }
                            Err(mpsc::TryRecvError::Empty) => yield_now().await,
                            Err(mpsc::TryRecvError::Disconnected) => return count,
                        }
                    }
                })
            })
            .collect();
        for task in tasks {
            assert_eq!(block_on(task).unwrap(), 5);
        }
        // Local futures that never end are destroyed by their worker.
        let dropped = Arc::new(AtomicUsize::new(0));
        let guard = Count(dropped.clone());
        block_on(runtime.spawn(async move {
            spawn_local(async move {
                let _guard = (guard, std::rc::Rc::new(()));
                pending::<()>().await
            })
            .detach();
        }))
        .unwrap();
        runtime.shutdown(LIMIT).unwrap();
        assert_eq!(dropped.load(SeqCst), 1);
    });
}

/// A cancelled task gives its number to the next one while its own handle still exists.
#[test]
fn a_late_handle_leaves_the_next_local_task_alone() {
    within(|| {
        let runtime = runtime(1);
        let (done, result) = mpsc::channel();
        block_on(runtime.spawn(async move {
            spawn_local(async move {
                let old = spawn_local(pending::<i32>());
                old.abort();
                yield_now().await;
                let next = spawn_local(async {
                    yield_now().await;
                    7
                });
                drop(old);
                done.send(next.await).unwrap();
            })
            .detach();
        }))
        .unwrap();
        assert_eq!(result.recv().unwrap(), Ok(7));
        runtime.shutdown(LIMIT).unwrap();
    });
}

#[test]
fn stale_local_handles_do_not_change_reused_entries_in_histories() {
    within(|| {
        let builder = Builder::new(1);
        #[cfg(feature = "replacement-candidate")]
        let builder = builder.replacement_candidate(true);
        let runtime = builder.build().unwrap();
        let (done, histories) = mpsc::channel();
        block_on(runtime.spawn(async move {
            spawn_local(async move {
                for seed in 0..if cfg!(miri) { 2 } else { 64 } {
                    let mut rng = ritsu_check::Rng::new(seed);
                    let drops = Arc::new(AtomicUsize::new(0));
                    let mut stale = Vec::new();
                    for n in 0..=rng.below(8) {
                        let guard = Count(drops.clone());
                        let old = spawn_local(async move {
                            let _guard = guard;
                            pending::<u64>().await
                        });
                        old.abort();
                        while drops.load(SeqCst) == n {
                            yield_now().await;
                        }
                        stale.push(old);
                    }
                    let next = spawn_local(async move { seed });
                    if rng.below(2) == 0 {
                        yield_now().await;
                    }
                    while !stale.is_empty() {
                        let old = stale.swap_remove(rng.below(stale.len()));
                        match rng.below(3) {
                            0 => drop(old),
                            1 => old.detach(),
                            _ => assert_eq!(old.await, Err(JoinError::Cancelled), "seed {seed}"),
                        }
                    }
                    assert_eq!(next.await, Ok(seed), "seed {seed}");
                }
                done.send(()).unwrap();
            })
            .detach();
        }))
        .unwrap();
        histories.recv().unwrap();
        runtime.shutdown(LIMIT).unwrap();
    });
}

/// Panics when it is dropped, and before that in its poll if it has no output.
struct Hostile<T>(Option<T>);
impl<T> Drop for Hostile<T> {
    fn drop(&mut self) {
        panic!("dropped");
    }
}
impl<T: Unpin> Future for Hostile<T> {
    type Output = T;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<T> {
        Poll::Ready(self.0.take().expect("polled"))
    }
}

/// Each destructor of a user runs alone, as for a task that can move. Two panics at once would
/// end the process.
#[test]
fn a_local_task_may_panic_in_its_poll_and_in_its_destructors() {
    within(|| {
        let runtime = runtime(1);
        let (done, results) = mpsc::channel();
        block_on(runtime.spawn(async move {
            spawn_local(async move {
                let polled = spawn_local(Hostile(None::<()>)).await;
                done.send(polled.unwrap_err().is_panic()).unwrap();
                let ended = spawn_local(Hostile(Some(Hostile(None::<()>)))).await;
                done.send(ended.err().unwrap().is_panic()).unwrap();
            })
            .detach();
        }))
        .unwrap();
        assert_eq!(results.iter().collect::<Vec<_>>(), [true, true]);
        runtime.shutdown(LIMIT).unwrap();
    });
}

/// As the output of a task that can move.
#[test]
fn a_local_output_that_nobody_takes_cannot_hurt_who_drops_the_handle() {
    within(|| {
        let runtime = runtime(1);
        let (done, results) = mpsc::channel();
        block_on(runtime.spawn(async move {
            spawn_local(async move {
                for detach in [false, true] {
                    let task = spawn_local(std::future::ready(Hostile(None::<()>)));
                    yield_now().await;
                    let end = || if detach { task.detach() } else { drop(task) };
                    let end = std::panic::AssertUnwindSafe(end);
                    done.send(std::panic::catch_unwind(end).is_ok()).unwrap();
                }
            })
            .detach();
        }))
        .unwrap();
        assert_eq!(results.iter().collect::<Vec<_>>(), [true, true]);
        runtime.shutdown(LIMIT).unwrap();
    });
}

/// Not even an `Instant` can be that late.
#[test]
fn a_time_without_an_end_is_no_failure() {
    use ritsu_core_proto::source::sleep;
    within(|| {
        for watch in [None, Some(Duration::MAX)] {
            let runtime = Builder::new(1).watch(watch).build().unwrap();
            let nap = runtime.spawn(sleep(Duration::MAX));
            let limits = Limits {
                time: Some(Duration::MAX),
                ..Limits::default()
            };
            let scope = Scope::new(runtime.spawner(), limits);
            assert_eq!(block_on(scope.try_spawn(async { 7 }).unwrap()), Ok(7));
            assert!(!nap.is_finished());
            // A live scope would rearm on the permanent process thread at shutdown.
            #[cfg(miri)]
            drop(scope);
            runtime.shutdown(LIMIT).unwrap();
            assert_eq!(block_on(nap), Err(JoinError::Cancelled));
        }
    });
}

/// The look at the others would hide a lost wake for a millisecond. Here it comes after an
/// hour, so whatever waits for it hangs. Only a single task behind a blocked one needs it.
#[test]
fn nothing_but_a_lone_task_behind_a_blocked_one_needs_the_look() {
    within(|| {
        let every = Some(Duration::from_secs(3600));
        let runtime = Builder::new(2).watch(every).build().unwrap();
        for round in 0..if cfg!(miri) { 3 } else { 300 } {
            // Workers that just fell asleep and such that rest.
            thread::sleep(Duration::from_micros(round * 37 % 2000));
            block_on(runtime.spawn(async {})).unwrap();
            // Two tasks behind a blocked one. A sleeper is called for them.
            block_on(runtime.spawn(async {
                let (done, first) = mpsc::channel();
                for _ in 0..2 {
                    let done = done.clone();
                    // The parent waits for the first one only.
                    let child = async move {
                        let _ = done.send(());
                    };
                    Spawner::current().unwrap().spawn(child).detach();
                }
                first.recv().unwrap();
            }))
            .unwrap();
            let nap = ritsu_core_proto::source::sleep(Duration::from_micros(round * 53 % 1500));
            block_on(runtime.spawn(nap)).unwrap();
        }
        runtime.shutdown(LIMIT).unwrap();
    });
}

#[test]
fn local_and_movable_tasks_take_turns() {
    within(|| {
        let runtime = runtime(1);
        // Each side runs until the other one has run ten times.
        let turns = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
        async fn side(turns: Arc<[AtomicUsize; 2]>, me: usize) {
            while turns[1 - me].load(SeqCst) < 10 {
                turns[me].fetch_add(1, SeqCst);
                yield_now().await;
            }
            turns[me].fetch_add(10, SeqCst);
        }
        let other = turns.clone();
        block_on(runtime.spawn(async move {
            spawn_local(side(other.clone(), 0)).detach();
            side(other, 1).await;
        }))
        .unwrap();
        while turns[0].load(SeqCst) < 10 {
            thread::yield_now();
        }
        runtime.shutdown(LIMIT).unwrap();
    });
}

#[test]
fn a_scope_limits_its_tasks_and_their_children() {
    within(|| {
        let runtime = runtime(2);
        let scope = Scope::new(
            runtime.spawner(),
            Limits {
                tasks: Some(3),
                ..Limits::default()
            },
        );
        let parent = scope.try_spawn(async {
            let spawner = Spawner::current().unwrap();
            let first = spawner.spawn(pending::<()>());
            yield_now().await;
            let second = spawner.spawn(pending::<()>());
            let third = spawner.spawn(async {});
            assert!(matches!(third.await, Err(JoinError::Full)));
            drop((first, second));
        });
        block_on(parent.ok().unwrap()).unwrap();
        while scope.used().tasks != Some(0) {
            thread::yield_now();
        }
        let tasks: Vec<_> = (0..3)
            .map(|_| scope.try_spawn(pending::<()>()).ok().unwrap())
            .collect();
        assert!(scope.try_spawn(pending::<()>()).is_err());
        drop(tasks);
        while scope.used().tasks != Some(0) {
            thread::yield_now();
        }
    });
}

// Thieves take half of a long queue again and again, while its tasks yield and come back to
// its end and new ones arrive.
#[test]
fn a_long_queue_that_changes_can_be_stolen_from() {
    within(|| {
        let count = if cfg!(miri) { 20 } else { 10_000 };
        let runtime = runtime(4);
        let turns = Arc::new(AtomicUsize::new(0));
        let total = turns.clone();
        let parent = runtime.spawn(async move {
            let spawner = Spawner::current().unwrap();
            let children: Vec<_> = (0..count)
                .map(|_| {
                    let turns = turns.clone();
                    spawner.spawn(async move {
                        for _ in 0..5 {
                            turns.fetch_add(1, SeqCst);
                            yield_now().await;
                        }
                    })
                })
                .collect();
            for child in children {
                child.await.unwrap();
            }
        });
        block_on(parent).unwrap();
        assert_eq!(total.load(SeqCst), 5 * count);
    });
}

#[test]
fn the_panic_of_the_poll_is_reported_and_not_that_of_the_destructor() {
    struct Twice;
    impl Future for Twice {
        type Output = ();
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
            panic!("poll")
        }
    }
    impl Drop for Twice {
        fn drop(&mut self) {
            panic!("destructor")
        }
    }
    let runtime = runtime(1);
    let error = runtime.block_on(runtime.spawn(Twice)).unwrap_err();
    assert_eq!(error.into_panic().downcast_ref(), Some(&"poll"));
    // Longer than the clock can count, so without a limit.
    runtime.shutdown(Duration::MAX).unwrap();
}

#[cfg(unix)]
mod sockets {
    use super::*;
    use std::{
        sync::Mutex,
        task::{Wake, Waker},
    };

    /// A waker that runs while the worker looks for events, and blocks it there.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not know a flag that the event queue uses")]
    fn nothing_is_polled_after_a_shutdown_gave_the_worker_up() {
        struct Block(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>);
        impl Wake for Block {
            fn wake(self: Arc<Self>) {
                self.0.send(()).unwrap();
                self.1.lock().unwrap().recv_timeout(LIMIT).unwrap();
            }
        }
        within(|| {
            let runtime = Builder::new(1).watch(None).build().unwrap();
            let (entered, inside) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let polls = Arc::new(AtomicUsize::new(0));
            let seen = polls.clone();
            let task = runtime.spawn(async move {
                let (one, mut two) = std::os::unix::net::UnixStream::pair().unwrap();
                let mut one = ritsu_core_proto::unix::UnixStream::from_std(one).unwrap();
                let waker = Waker::from(Arc::new(Block(entered, Mutex::new(gate))));
                let mut byte = [0];
                let mut read = std::pin::pin!(one.read(&mut byte));
                assert!(read
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending());
                std::io::Write::write_all(&mut two, b"x").unwrap();
                // The task is always ready, so the worker only looks at the events between two turns.
                loop {
                    seen.fetch_add(1, SeqCst);
                    ritsu::coop::yield_now().await;
                }
            });
            inside.recv_timeout(LIMIT).unwrap();
            let before = polls.load(SeqCst);
            assert_eq!(runtime.shutdown(Duration::ZERO).unwrap_err().workers, [0]);
            release.send(()).unwrap();
            let next = Builder::new(1).build().unwrap();
            assert!(next.block_on(task).unwrap_err().is_cancelled());
            assert_eq!(polls.load(SeqCst), before);
        });
    }
}

/// The future holds a reference into itself across its awaits, and it is polled on more than one
/// worker: a wake from outside gives it to the workers in turn. Miri checks the reference.
#[test]
fn a_future_that_borrows_from_itself_moves_between_workers() {
    within(|| {
        let runtime = runtime(2);
        let (send, wakers) = mpsc::channel::<Waker>();
        let task = runtime.spawn(async move {
            let mut data = [0u32; 4];
            let last = &mut data[3];
            let mut workers = HashSet::new();
            for _ in 0..8 {
                *last += 1;
                workers.insert(thread::current().id());
                let mut waiting = true;
                poll_fn(|context| {
                    if std::mem::take(&mut waiting) {
                        send.send(context.waker().clone()).unwrap();
                        return Poll::Pending;
                    }
                    Poll::Ready(())
                })
                .await;
            }
            (data[3], workers.len())
        });
        // Until the task has ended and dropped the sender.
        for waker in wakers {
            // Most wakes then find a task that has paused. An earlier one keeps its worker.
            thread::sleep(Duration::from_millis(5));
            waker.wake();
        }
        let (polls, workers) = block_on(task).unwrap();
        assert_eq!(polls, 8);
        assert!(workers > 1, "never moved");
    });
}
