//! Look inside the last destructor, before the worker can report retirement.
use super::{block_on, current, Builder, Header, Kind, Own, Rolls, Runtime, LOOK_AFTER, UNLISTED};
use crate::{
    local::spawn_local,
    task::{self, Handle, JoinError, Runnable},
};
use std::{
    future::{pending, poll_fn},
    sync::{
        atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Poll, Wake, Waker},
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
fn system_model_worker_start_park_exit_and_join() {
    type ExitGuard = OnDrop<Box<dyn FnOnce()>>;
    thread_local! {
        static AT_EXIT: std::cell::RefCell<Option<ExitGuard>> =
            const { std::cell::RefCell::new(None) };
    }
    let mut previous = None;
    for stop_at in ["Spawned", "Running", "Parked", "Parked"] {
        let (started, start) = mpsc::channel();
        let (entered, enter) = mpsc::channel();
        let (exiting, exit) = mpsc::channel();
        let (returning, wait) = mpsc::channel();
        let returned = Arc::new(AtomicUsize::new(0));
        let receipt = returned.clone();
        crate::sys::thread::before_next_spawn(move || {
            AT_EXIT.with(|at| {
                *at.borrow_mut() = Some(OnDrop(Some(Box::new(move || {
                    let _ = exiting.send(());
                    if wait.recv_timeout(LONG).is_ok() {
                        receipt.fetch_add(1, SeqCst);
                    }
                }))));
            });
            let _ = started.send(thread::current().id());
            let _ = enter.recv_timeout(LONG);
        });
        let runtime = Builder::new(1).watch(None).build().unwrap();
        // Release the gates before Runtime::drop even if an assertion fails.
        let (entered, returning) = (entered, returning);
        let id = start.recv_timeout(LONG).unwrap();
        assert_ne!(previous, Some(id), "the successor has a fresh OS thread");
        previous = Some(id);
        let spawner = runtime.spawner();
        let shared = spawner.shared();
        if stop_at == "Spawned" {
            spawner.close();
        }
        entered.send(()).unwrap();
        match stop_at {
            "Running" => {
                let (polling, poll) = mpsc::channel();
                let (release, gate) = mpsc::channel();
                let task = runtime.spawn(async move {
                    polling.send(()).unwrap();
                    gate.recv_timeout(LONG).unwrap();
                });
                poll.recv_timeout(LONG).unwrap();
                spawner.close();
                release.send(()).unwrap();
                assert!(matches!(block_on(task), Ok(()) | Err(JoinError::Cancelled)));
            }
            "Parked" => {
                let end = std::time::Instant::now() + LONG;
                while !shared.driver.duty.is_parked(0) {
                    assert!(std::time::Instant::now() < end, "first park not reached");
                    thread::sleep(Duration::from_millis(1));
                }
                spawner.close();
            }
            _ => {}
        }
        exit.recv_timeout(LONG).unwrap();
        assert!(shared
            .exits
            .workers(&[0], Some(std::time::Instant::now()))
            .is_empty());
        assert_eq!(returned.load(SeqCst), 0, "TLS teardown is still held");
        assert!(shared.driver.is_closed());
        assert_eq!(block_on(spawner.spawn(async {})), Err(JoinError::Closed));
        returning.send(()).unwrap();
        drop(runtime);
        assert_eq!(
            returned.load(SeqCst),
            1,
            "drop must join the retired worker"
        );
    }
}

#[test]
fn releasing_the_role_does_not_release_the_watcher() {
    crate::marks::check_role_and_watcher();
}

#[cfg(not(miri))]
#[test]
fn shutdown_from_the_lookout_never_joins_itself() {
    let mut runtime = Builder::new(1).build().unwrap();
    runtime.spawner.shared().lookout.stop();
    runtime.lookout.take().unwrap().join().unwrap();
    let (send, checkout) = mpsc::channel::<Runtime>();
    let (done, finished) = mpsc::channel();
    runtime.lookout = Some(thread::spawn(move || {
        drop(checkout.recv_timeout(LONG).unwrap());
        done.send(()).unwrap();
    }));
    assert!(send.send(runtime).is_ok());
    finished
        .recv_timeout(LONG)
        .expect("lookout must not join itself");
}

#[cfg(not(miri))]
#[test]
fn finite_shutdown_joins_a_foreign_lookout_within_its_budget() {
    let mut runtime = Builder::new(1).build().unwrap();
    let spawner = runtime.spawner();
    spawner.shared().lookout.stop();
    runtime.lookout.take().unwrap().join().unwrap();
    let (release, wait) = mpsc::channel::<()>();
    runtime.lookout = Some(thread::spawn(move || wait.recv_timeout(LONG).unwrap()));
    let (send, done) = mpsc::channel();
    let shutdown = thread::spawn(move || send.send(runtime.shutdown(LONG)).unwrap());
    let shared = spawner.shared();
    assert!(shared
        .exits
        .workers(&[0], Some(std::time::Instant::now() + LONG))
        .is_empty());
    let before_release = done.recv_timeout(Duration::from_millis(100));
    release.send(()).unwrap();
    shutdown.join().unwrap();
    assert!(matches!(
        before_release,
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    done.try_recv().unwrap().unwrap();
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

#[cfg(not(miri))]
#[test]
fn handoffs_keep_the_batch_and_split_only_a_large_enough_surplus() {
    let runtime = Builder::new(2)
        .watch(None)
        .spread(super::Spread::Shortest)
        .build()
        .unwrap();
    let spawner = runtime.spawner();
    let (ready, waiting) = mpsc::channel();
    let holds: Vec<_> = spawner
        .0
        .iter()
        .map(|home| {
            let (release, held) = mpsc::channel::<()>();
            let ready = ready.clone();
            let has_pinned_work = home.worker == 1;
            spawner
                .start(
                    async move {
                        if has_pinned_work {
                            super::start_pinned(async {}).detach();
                        }
                        ready.send(()).unwrap();
                        let _ = held.recv_timeout(LONG);
                    },
                    home,
                    false,
                    None,
                    false,
                    Kind::Task,
                )
                .detach();
            release
        })
        .collect();
    for _ in &holds {
        waiting.recv_timeout(LONG).unwrap();
    }
    let queue = |worker| {
        spawner
            .start(async {}, &spawner.0[worker], false, None, false, Kind::Task)
            .detach()
    };
    queue(0);
    for _ in 0..18 {
        queue(1);
    }
    let shared = spawner.shared();
    let lengths = || std::array::from_fn(|worker| shared.workers[worker].lock().queue.movable());
    shared.level(0, 1);
    assert_eq!(lengths(), [1, 18]);
    queue(1);
    shared.level(0, 1);
    assert_eq!(lengths(), [10, 10]);

    let mut batch = shared.workers[0].lock().queue.take(2);
    shared.hand_or_keep(0, 1, &mut batch);
    assert!(batch.is_empty());
    assert_eq!(lengths(), [8, 12], "an open recipient keeps the batch");

    let now = crate::sys::time::now();
    let turns = std::array::from_fn::<_, 2, _>(|worker| shared.workers[worker].turns.load(SeqCst));
    let mut own = Own {
        me: 1,
        seen: vec![None; 2],
        patrol: now,
        scratch: crate::driver::Scratch::new(1),
        stolen: Vec::new(),
        kept: None,
        groups: vec![Vec::new(), Vec::new()],
        lengths: vec![0; 2],
        turns: vec![turns[0], turns[1].wrapping_sub(1)],
        turns_read: now - LOOK_AFTER,
        stuck: 0b10,
        dice: 2,
    };
    shared.note_turns(&mut own, 0b10);
    assert_eq!(own.stuck, 0b01, "only the unchanged busy turn is stuck");
    assert_eq!(own.turns, [turns[0], turns[1].wrapping_sub(1)]);
    own.turns_read = crate::sys::time::now() - LOOK_AFTER;
    shared.note_turns(&mut own, 0);
    assert_eq!(own.stuck, 0b01, "the peer can wake without being stuck");
    assert_eq!(own.turns, turns);

    shared.give_surplus(&mut own, 1);
    assert_eq!(lengths(), [8, 12]);
    for _ in 0..6 {
        queue(1);
    }
    shared.give_surplus(&mut own, 1);
    assert_eq!(lengths(), [13, 13]);

    for _ in 0..4 {
        queue(1);
    }
    for (sample, turn) in own.turns.iter_mut().zip(turns) {
        *sample = turn.wrapping_sub(1);
    }
    shared.place(&mut own, 4);
    let [peer, local] = lengths();
    assert_eq!(peer + local, 30, "placement preserves all queued work");
    assert!(peer > 13 && local >= 13, "only the new suffix can move");
    assert_eq!(own.lengths, [peer as u32, local as u32 + 1]);
    drop(holds);
}

#[test]
fn an_owner_with_only_a_pinned_runnable_has_work() {
    let runtime = Builder::new(1).build().unwrap();
    let owner = runtime.spawn(async {
        let here = current().unwrap();
        let shared = &here.home.shared;
        let worker = here.home.worker;
        assert!(!shared.has_work(worker));
        let pinned = super::start_pinned(async { 7 });
        assert_eq!(shared.workers[worker].lock().queue.len(), 0);
        assert!(shared.has_work(worker));
        pinned
    });
    let pinned = runtime.block_on(owner).unwrap();
    assert_eq!(runtime.block_on(pinned), Ok(7));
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

// A worker in Miri needs longer to leave than natively.
const SHORT: Duration = Duration::from_millis(if cfg!(miri) { 2_000 } else { 5 });
const LONG: Duration = Duration::from_secs(if cfg!(miri) { 600 } else { 60 });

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
