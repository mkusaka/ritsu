//! Look inside the last destructor, before the worker can report retirement.
use super::{block_on, current, Builder, Header, Kind, Rolls, Runtime, UNLISTED};
use crate::moving_core::{
    local::spawn_local,
    task::{self, Handle, JoinError, Runnable},
};
use std::{
    future::{pending, poll_fn, Future},
    pin::Pin,
    sync::{
        atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::Duration,
};

struct Observe(mpsc::Sender<(usize, usize, bool, bool)>);

impl Drop for Observe {
    fn drop(&mut self) {
        let owner = current().unwrap();
        let pinned = owner.pinned_count.get();
        let seen = owner.home.shared.with(0, |roll| {
            (
                roll.iter().count(),
                pinned,
                roll.is_done(),
                owner.told.get(),
            )
        });
        // A panic in Drop can become a task error. Check the observation outside.
        self.0.send(seen).unwrap();
    }
}

#[test]
fn releasing_the_role_does_not_release_the_watcher() {
    crate::moving_core::marks::check_role_and_watcher();
}

#[test]
fn immediate_refusal_does_not_allow_another_poll() {
    let runtime = Builder::new(1).build().unwrap();
    let (started, busy) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let active = runtime.spawn(async move {
        started.send(()).unwrap();
        wait.recv_timeout(LONG).unwrap();
    });
    busy.recv_timeout(LONG).unwrap();
    let queued = runtime.spawn(async {});
    // A refused waiter releases the worker while the closer is paused before E2.
    runtime.spawner.shared().stop_polling();
    release.send(()).unwrap();
    block_on(active).unwrap();
    assert!(block_on(queued).unwrap_err().is_cancelled());
    runtime.shutdown(LONG).unwrap();
}

#[test]
fn inventory_excludes_retired_tasks_before_roll_removal() {
    struct Sample(super::Spawner, mpsc::Sender<usize>);
    impl Drop for Sample {
        fn drop(&mut self) {
            self.1.send(self.0.inventory().tasks).unwrap();
        }
    }
    let runtime = Builder::new(1).build().unwrap();
    let (send, seen) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let sample = Sample(runtime.spawner(), send);
    runtime
        .spawn(async move {
            wait.recv_timeout(LONG).unwrap();
            sample
        })
        .detach();
    assert_eq!(runtime.spawner().inventory().tasks, 1);
    release.send(()).unwrap();
    assert_eq!(seen.recv_timeout(LONG).unwrap(), 0);
    runtime.shutdown(LONG).unwrap();
}

#[test]
fn listed_through_destruction() {
    for pinned in [false, true] {
        for cancel in [false, true] {
            let runtime = Builder::new(1).build().unwrap();
            let spawner = runtime.spawner();
            let (send, seen) = mpsc::channel();
            let guard = Observe(send);
            let (send, started) = mpsc::channel();
            let mut first = Some(send);
            let work = poll_fn(move |cx| {
                let _ = &guard;
                if let Some(send) = first.take() {
                    send.send(cx.waker().clone()).unwrap();
                    return Poll::Pending;
                }
                Poll::Ready(())
            });
            if pinned {
                block_on(runtime.spawn(async move { spawn_local(work).detach() })).unwrap();
            } else {
                runtime.spawn(work).detach();
            }
            let wake = started.recv().unwrap();
            spawner.shared().refuse();
            let limit = Duration::from_secs(5);
            if cancel {
                runtime.shutdown(limit).unwrap();
            } else {
                wake.wake();
                runtime.shutdown_graceful(limit, limit).unwrap();
            }
            let (listed, local, done, told) = seen.recv().unwrap();
            assert!(!done);
            assert_eq!(local, usize::from(pinned));
            if pinned {
                // Its parent may still await deferred removal from the roll.
                assert!(!told);
            } else {
                assert_eq!(listed, 1);
            }
            assert!(spawner.shared().with(0, |roll| roll.is_done()));
        }
    }
}

#[test]
fn nearest_owns_the_right_driver_in_nested_and_foreign_contexts() {
    assert!(super::nearest().is_err());
    let outer = Builder::new(1).build().unwrap();
    let inner = Builder::new(1).build().unwrap();
    let a = outer.spawner();
    let b = inner.spawner();
    let retained = block_on(outer.spawn(async move {
        let (driver, worker) = super::nearest().unwrap();
        assert_eq!(worker, Some(0));
        assert!(super::Arc::ptr_eq(&driver, &a.shared().driver));
        let from_outside = |spawner: &super::Spawner| {
            let (found, worker) = super::nearest().unwrap();
            assert_eq!(worker, None);
            assert!(super::Arc::ptr_eq(&found, &spawner.shared().driver));
        };
        inner.block_on(async { from_outside(&b) });
        block_on(async { from_outside(&a) });
        assert_eq!(super::nearest().unwrap().1, Some(0));
        driver
    }))
    .unwrap();
    drop(outer);
    assert!(retained.is_closed());
    assert!(super::nearest().is_err());
}

#[test]
fn concurrent_home_selection_returns_a_home_of_the_same_runtime() {
    let runtime = Builder::new(3).build().unwrap();
    let spawner = runtime.spawner();
    spawner.shared().turn.store(usize::MAX - 1, SeqCst);
    thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                for _ in 0..6 {
                    let home = spawner.next_home();
                    assert!(Arc::ptr_eq(home, &spawner.0[home.worker]));
                    assert!(Arc::ptr_eq(&home.shared, &spawner.0[0].shared));
                }
            });
        }
    });
}

const SHORT: Duration = Duration::from_millis(5);
const LONG: Duration = Duration::from_secs(60);

/// Runs this when it is dropped.
struct OnDrop<F: FnOnce()>(Option<F>);
impl<F: FnOnce()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        self.0.take().unwrap()();
    }
}

/// An accepted task in the hand of a thread outside that has woken or aborted it and has not gone on.
/// `Spawner::start` without the queue. `schedule` is how that thread goes on.
fn held(runtime: &Runtime, end: impl FnOnce() + Send + 'static) -> (Runnable<Header>, Handle<()>) {
    let end = OnDrop(Some(end));
    let header = Header {
        #[cfg(feature = "counters")]
        stamp: Default::default(),
        home: runtime.spawner.0[0].clone(),
        slot: AtomicU32::new(UNLISTED),
        pinned: false,
        seated: false,
        limit: None,
    };
    let work = async move {
        let _end = end;
        pending().await
    };
    let (task, handle) = task::new(work, header);
    let shared = runtime.spawner.shared();
    let place = shared.with(0, |roll| roll.admit(task.reference(), Kind::Task));
    let place = place.unwrap_or_else(|_| panic!("it is open"));
    task.header().slot.store(place, SeqCst);
    (task, handle)
}

#[test]
fn unlocking_a_queue_publishes_its_updated_hints() {
    let runtime = Builder::new(1).build().unwrap();
    let worker = super::Worker::new(0);
    let (task, handle) = held(&runtime, || ());
    let mut locked = worker.lock();
    locked.push(task).by_itself();
    assert_eq!(worker.queued.load(SeqCst), 0);
    drop(locked);
    let hints = || (worker.queued.load(SeqCst), worker.movable.load(SeqCst));
    assert_eq!(hints(), (1, 1));
    let task = worker.lock().queue.pop().unwrap();
    assert_eq!(hints(), (0, 0));
    drop(task);
    assert_eq!(block_on(handle), Err(JoinError::Cancelled));
}

fn runtime() -> Runtime {
    Builder::new(2).build().unwrap()
}

/// Fails instead of hanging.
fn within(test: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let thread = thread::spawn(move || {
        test();
        let _ = done.send(());
    });
    let result = wait.recv_timeout(LONG);
    assert_ne!(result, Err(mpsc::RecvTimeoutError::Timeout), "no progress");
    thread.join().unwrap();
}

#[test]
fn a_task_that_a_thread_outside_keeps_is_an_error_at_the_deadline() {
    let ends: [fn(Runtime) -> Result<(), super::Stuck>; 2] = [
        |runtime| runtime.shutdown(SHORT),
        |runtime| runtime.shutdown_graceful(Duration::ZERO, SHORT),
    ];
    for end in ends {
        // A worker that has not left within the limit is named too. Then try again.
        within(move || while !is_left_at_the_deadline(end) {});
    }
}

/// False if a worker was too slow to see it.
fn is_left_at_the_deadline(end: fn(Runtime) -> Result<(), super::Stuck>) -> bool {
    let runtime = runtime();
    let gone = Arc::new(AtomicUsize::new(0));
    let count = gone.clone();
    let (task, handle) = held(&runtime, move || {
        count.fetch_add(1, SeqCst);
    });
    let error = end(runtime).unwrap_err();
    assert_eq!(error.tasks, 1);
    assert_eq!(gone.load(SeqCst), 0);
    let shared = task.header().home.shared.clone();
    shared.schedule(task);
    assert_eq!(block_on(handle), Err(JoinError::Cancelled));
    assert_eq!(gone.load(SeqCst), 1);
    if !error.workers.is_empty() {
        return false;
    }
    assert_eq!(error.to_string(), "tasks left to threads outside: 1");
    true
}

#[test]
#[cfg(not(miri))]
fn migrated_task_delivers_hostile_callbacks_on_its_new_worker() {
    struct Notify {
        worker: usize,
        spawner: super::Spawner,
        began: mpsc::Sender<(usize, usize)>,
        resume: Mutex<mpsc::Receiver<()>>,
        spawned: mpsc::Sender<()>,
    }
    impl Wake for Notify {
        fn wake(self: Arc<Self>) {
            let worker = current().unwrap().home.worker;
            let tasks = self.spawner.inventory().tasks;
            let spawned = self.spawned.clone();
            self.spawner
                .spawn(async move { spawned.send(()).unwrap() })
                .detach();
            self.began.send((worker, tasks)).unwrap();
            self.resume.lock().unwrap().recv_timeout(LONG).unwrap();
            assert_eq!(worker, self.worker);
            panic!("join wake panic must not unwind the worker");
        }
    }
    within(|| {
        let runtime = runtime();
        let spawner = runtime.spawner();
        let (polled, first) = mpsc::channel();
        let (blocked, pinned) = mpsc::channel();
        let (unpin, wait) = mpsc::channel();
        let (dropping, drop_started) = mpsc::channel();
        let (finish_drop, drop_resume) = mpsc::channel();
        let (spawned, child) = mpsc::channel();
        let on_drop = OnDrop(Some({
            let spawner = spawner.clone();
            let spawned = spawned.clone();
            move || {
                spawner
                    .spawn(async move { spawned.send(()).unwrap() })
                    .detach();
                dropping.send(current().unwrap().home.worker).unwrap();
                drop_resume.recv_timeout(LONG).unwrap();
                panic!("migrated future destructor");
            }
        }));
        let mut begin = Some((polled, blocked, wait));
        let mut handle = runtime.spawn(poll_fn(move |cx| {
            let _ = &on_drop;
            if let Some((polled, blocked, wait)) = begin.take() {
                spawn_local(async move {
                    blocked.send(()).unwrap();
                    wait.recv_timeout(LONG).unwrap();
                })
                .detach();
                polled
                    .send((current().unwrap().home.worker, cx.waker().clone()))
                    .unwrap();
                Poll::Pending
            } else {
                Poll::Ready(7)
            }
        }));
        let (initial, task_waker) = first.recv_timeout(LONG).unwrap();
        pinned.recv_timeout(LONG).unwrap();
        let (began, woken) = mpsc::channel();
        let (finish_wake, resume) = mpsc::channel();
        let waker = Waker::from(Arc::new(Notify {
            worker: 1 - initial,
            spawner,
            began,
            resume: Mutex::new(resume),
            spawned,
        }));
        let mut cx = Context::from_waker(&waker);
        assert!(Pin::new(&mut handle).poll(&mut cx).is_pending());
        let spawner = runtime.spawner();
        let deliver = spawner.start(
            async move { task_waker.wake() },
            &spawner.0[1 - initial],
            false,
            None,
            false,
            Kind::Task,
        );
        assert_eq!(drop_started.recv_timeout(LONG).unwrap(), 1 - initial);
        assert!(Pin::new(&mut handle).poll(&mut cx).is_pending());
        finish_drop.send(()).unwrap();
        let (worker, tasks) = woken.recv_timeout(LONG).unwrap();
        assert_eq!(worker, 1 - initial);
        assert!(tasks > 0);
        assert!(block_on(handle).unwrap_err().is_panic());
        finish_wake.send(()).unwrap();
        unpin.send(()).unwrap();
        block_on(deliver).unwrap();
        for _ in 0..2 {
            child.recv_timeout(LONG).unwrap();
        }
        runtime.shutdown(LONG).unwrap();
    });
}

#[test]
#[cfg(not(miri))]
fn half_queue_steal_keeps_abort_drop_and_panic_on_one_right() {
    struct PanicWake(mpsc::Sender<usize>);
    impl Wake for PanicWake {
        fn wake(self: Arc<Self>) {
            self.0.send(current().unwrap().home.worker).unwrap();
            panic!("join callback on the thief");
        }
    }
    within(|| {
        let runtime = runtime();
        let spawner = runtime.spawner();
        let (owners, owner) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let victim = runtime.spawn(async move {
            owners.send(current().unwrap().home.worker).unwrap();
            wait.recv_timeout(LONG).unwrap();
        });
        let home = owner.recv_timeout(LONG).unwrap();
        let other = 1 - home;
        let (ready, inside) = mpsc::channel();
        let (go, wait_for_work) = mpsc::channel();
        let (moved, half) = mpsc::channel();
        let (let_thief_poll, thief_can_poll) = mpsc::channel();
        let shared = spawner.clone();
        let thief = spawner.start(
            async move {
                assert_eq!(current().unwrap().home.worker, other);
                ready.send(()).unwrap();
                wait_for_work.recv_timeout(LONG).unwrap();
                let shared = shared.shared();
                assert!(shared.steal(other, home, &mut Vec::new()));
                let sizes = (
                    shared.workers[home].lock().queue.movable(),
                    shared.workers[other].lock().queue.movable(),
                );
                moved.send(sizes).unwrap();
                thief_can_poll.recv_timeout(LONG).unwrap();
            },
            &spawner.0[other],
            false,
            None,
            false,
            Kind::Task,
        );
        inside.recv_timeout(LONG).unwrap();
        let (dropped, drops) = mpsc::channel();
        let (nested, ran_nested) = mpsc::channel();
        let mut tasks: Vec<_> = (0..4)
            .map(|id| {
                let (dropped, nested, submit) = (dropped.clone(), nested.clone(), spawner.clone());
                let guard = OnDrop(Some(move || {
                    let worker = current().unwrap().home.worker;
                    dropped.send((id, worker)).unwrap();
                    if id == 0 {
                        submit
                            .spawn(async move { nested.send(()).unwrap() })
                            .detach();
                    }
                    if id == 1 {
                        panic!("secondary destructor");
                    }
                }));
                spawner.start(
                    poll_fn(move |_| {
                        let _ = &guard;
                        assert_ne!(id, 0, "aborted stolen task was polled");
                        assert_ne!(id, 2, "task with dropped handle was polled");
                        if id == 1 {
                            panic!("primary stolen poll");
                        }
                        Poll::Ready(id)
                    }),
                    &spawner.0[home],
                    false,
                    None,
                    false,
                    Kind::Task,
                )
            })
            .collect();
        drop(dropped);
        let keep = tasks.pop().unwrap();
        let discard = tasks.pop().unwrap();
        let mut panics = tasks.pop().unwrap();
        let abort = tasks.pop().unwrap();
        let (wakes, woken) = mpsc::channel();
        let waker = Waker::from(Arc::new(PanicWake(wakes)));
        assert!(Pin::new(&mut panics)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        // Abort before extraction; drop the unclaimed handle after extraction.
        abort.abort();
        go.send(()).unwrap();
        assert_eq!(half.recv_timeout(LONG).unwrap(), (2, 2));
        drop(discard);
        let_thief_poll.send(()).unwrap();
        assert_eq!(woken.recv_timeout(LONG).unwrap(), other);
        assert_eq!(block_on(abort), Err(JoinError::Cancelled));
        assert_eq!(
            block_on(panics)
                .unwrap_err()
                .into_panic()
                .downcast_ref::<&str>(),
            Some(&"primary stolen poll")
        );
        ran_nested.recv_timeout(LONG).unwrap();
        release.send(()).unwrap();
        block_on(victim).unwrap();
        block_on(thief).unwrap();
        assert_eq!(block_on(keep), Ok(3));
        runtime.shutdown(LONG).unwrap();
        let mut seen: Vec<_> = drops.try_iter().collect();
        seen.sort_unstable();
        assert_eq!(seen.len(), 4);
        assert_eq!(&seen[..2], &[(0, other), (1, other)]);
        assert_eq!((seen[2].0, seen[3].0), (2, 3));
    });
}

#[test]
fn shutdown_joins_worker_after_cleanup_and_join_publication() {
    struct WakeGate(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>);
    impl Wake for WakeGate {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
            self.1.lock().unwrap().recv_timeout(LONG).unwrap();
        }
    }
    within(|| {
        let runtime = Builder::new(1).build().unwrap();
        let spawner = runtime.spawner();
        let (send, polled) = mpsc::channel();
        let (cleaning, in_drop) = mpsc::channel();
        let (finish_drop, drop_resume) = mpsc::channel();
        let guard = OnDrop(Some(move || {
            cleaning.send(()).unwrap();
            drop_resume.recv_timeout(LONG).unwrap();
        }));
        let mut handle = runtime.spawn(async move {
            let _guard = guard;
            send.send(()).unwrap();
            pending::<()>().await;
        });
        polled.recv_timeout(LONG).unwrap();
        let (wake_started, in_wake) = mpsc::channel();
        let (finish_wake, wake_resume) = mpsc::channel();
        let waker = Waker::from(Arc::new(WakeGate(wake_started, Mutex::new(wake_resume))));
        let mut cx = Context::from_waker(&waker);
        assert!(Pin::new(&mut handle).poll(&mut cx).is_pending());
        let (done, joined) = mpsc::channel();
        let closer = thread::spawn(move || done.send(runtime.shutdown(LONG)).unwrap());
        in_drop.recv_timeout(LONG).unwrap();
        assert!(Pin::new(&mut handle).poll(&mut cx).is_pending());
        assert!(spawner
            .shared()
            .with(0, |roll| roll.iter().count() == 1 && !roll.is_done()));
        finish_drop.send(()).unwrap();
        in_wake.recv_timeout(LONG).unwrap();
        assert!(block_on(handle).unwrap_err().is_cancelled());
        assert_eq!(joined.try_recv().err(), Some(mpsc::TryRecvError::Empty));
        finish_wake.send(()).unwrap();
        joined.recv_timeout(LONG).unwrap().unwrap();
        closer.join().unwrap();
        assert!(spawner.shared().with(0, |roll| roll.is_done()));
    });
}

#[test]
fn a_shutdown_waits_for_the_thread_that_destroys_the_last_task() {
    within(|| {
        let runtime = runtime();
        let spawner = runtime.spawner();
        let gone = Arc::new(AtomicUsize::new(0));
        // The destructor of the first one wakes the second, which this thread destroys within it.
        let count = gone.clone();
        let (second, _) = held(&runtime, move || {
            count.fetch_add(1, SeqCst);
        });
        let count = gone.clone();
        let (first, _) = held(&runtime, move || {
            let shared = second.header().home.shared.clone();
            shared.schedule(second);
            count.fetch_add(1, SeqCst);
        });
        let outside = thread::spawn(move || {
            while !spawner.shared().driver.is_closed() {
                thread::yield_now();
            }
            // All workers leave now or have left.
            thread::sleep(SHORT);
            spawner.shared().schedule(first);
        });
        runtime.shutdown(LONG).unwrap();
        assert_eq!(gone.load(SeqCst), 2);
        outside.join().unwrap();
    });
}

#[test]
fn a_drop_does_not_wait_for_a_thread_outside() {
    within(|| {
        let runtime = runtime();
        let (send, gone) = mpsc::channel();
        let (task, _) = held(&runtime, move || send.send(()).unwrap());
        drop(runtime);
        assert!(gone.try_recv().is_err());
        let shared = task.header().home.shared.clone();
        shared.schedule(task);
        gone.try_recv().unwrap();
    });
}

#[test]
fn an_announced_waker_can_drop_the_runtime_directly() {
    struct Ends(Mutex<Option<Runtime>>, mpsc::Sender<()>);
    impl Wake for Ends {
        fn wake(self: Arc<Self>) {
            let runtime = self.0.lock().unwrap().take().unwrap();
            drop(runtime);
            self.1.send(()).unwrap();
        }
    }
    let runtime = runtime();
    let spawner = runtime.spawner();
    let (send, ended) = mpsc::channel();
    let waker = Waker::from(Arc::new(Ends(Mutex::new(Some(runtime)), send)));
    spawner.announce([waker].into_iter().collect());
    ended.recv_timeout(Duration::from_secs(5)).unwrap();
}

struct Schedules(Mutex<Option<Runnable<Header>>>);
impl Wake for Schedules {
    fn wake(self: Arc<Self>) {
        let task = self.0.lock().unwrap().take().unwrap();
        let shared = task.header().home.shared.clone();
        shared.schedule(task);
    }
}

/// A destructor on a thread outside ends the runtime. Its own task is still listed, and waiting for
/// that would never end.
#[test]
fn a_destructor_outside_can_end_the_runtime() {
    let ends: [fn(Runtime); 3] = [
        |runtime| runtime.shutdown(Duration::MAX).unwrap(),
        |runtime| {
            let ever = Duration::MAX;
            runtime.shutdown_graceful(ever, ever).unwrap();
        },
        drop,
    ];
    for (end, called) in ends.into_iter().flat_map(|end| [(end, false), (end, true)]) {
        within(move || {
            let runtime = runtime();
            let spawner = runtime.spawner();
            let (give, take) = mpsc::channel::<Runtime>();
            let (send, ended) = mpsc::channel();
            let (task, _) = held(&runtime, move || {
                end(take.recv().unwrap());
                send.send(()).unwrap();
            });
            spawner.close();
            // Only then no worker takes it.
            while !(0..2).all(|at| spawner.shared().workers[at].lock().queue.closed) {
                thread::yield_now();
            }
            give.send(runtime).unwrap();
            if called {
                // On the thread that tells whoever waited for something of the runtime.
                let task = Mutex::new(Some(task));
                let waker = Waker::from(Arc::new(Schedules(task)));
                spawner.announce([waker].into_iter().collect());
            } else {
                spawner.shared().schedule(task);
            }
            ended.recv().unwrap();
        });
    }
}
