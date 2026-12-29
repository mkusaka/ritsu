//! The end of a runtime in a simulated world, with threads that are held up. The watcher is off,
//! so a ring or a wake that is lost is a deadlock.
#![cfg(not(miri))]
use ritsu_check::{
    sim::{Faults, World},
    simulate_stalls, Rng,
};
use ritsu_core_shuttle::{
    local::spawn_local,
    runtime::{block_on, Builder, Runtime, Spawner},
    scope::{Limits, Scope},
    task::{Handle, JoinError},
};
use shuttle::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Mutex,
    },
    thread,
};
use std::{
    future::{pending, poll_fn},
    sync::Arc,
    task::{Poll, Waker},
    time::Duration,
};

const CALM: Faults = Faults {
    late: 0,
    repeated: 0,
    lost: 0,
    spurious: 0,
    short: 0,
};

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

/// Tasks sleep here until somebody opens it.
#[derive(Default)]
struct Gate(Mutex<(bool, Vec<Waker>)>);
impl Gate {
    fn open(&self) {
        let mut state = self.0.lock().unwrap();
        state.0 = true;
        let waiting = std::mem::take(&mut state.1);
        drop(state);
        waiting.into_iter().for_each(Waker::wake);
    }
    async fn passed(&self) {
        poll_fn(|context| {
            let mut state = self.0.lock().unwrap();
            if state.0 {
                return Poll::Ready(());
            }
            state.1.push(context.waker().clone());
            Poll::Pending
        })
        .await
    }
}

/// A future that is still there.
struct Alive(Arc<AtomicUsize>);
impl Alive {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, SeqCst);
        Self(count.clone())
    }
}
impl Drop for Alive {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

fn builder(rng: &mut Rng) -> Builder {
    Builder::new(1 + rng.below(3)).watch(None)
}

fn is_closed<T>(result: &Result<T, JoinError>) -> bool {
    matches!(result, Err(JoinError::Closed))
}

/// Without an end of the grace, an accepted task runs to its end. That includes tasks that sleep on
/// a worker that sleeps, children and local tasks, whoever spawns them and whenever.
fn accepted_is_done(mut rng: Rng, end: impl FnOnce(Runtime) + Send + 'static) {
    let runtime = builder(&mut rng).build().unwrap();
    let alive = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Gate::default());
    let mut tasks = Vec::new();
    for _ in 0..1 + rng.below(3) {
        let (guard, gate, alive) = (Alive::new(&alive), gate.clone(), alive.clone());
        let (turns, local) = (rng.below(3), rng.below(2) == 0);
        tasks.push(runtime.spawn(async move {
            let _guard = guard;
            for _ in 0..turns {
                yield_now().await;
            }
            let guard = Alive::new(&alive);
            let work = async move {
                let _guard = guard;
                gate.passed().await;
                yield_now().await;
            };
            if local {
                // The guard tells whether it ended.
                spawn_local(work).detach();
                return Ok(());
            }
            Spawner::current().unwrap().spawn(work).await
        }));
    }
    let outside = {
        let (spawner, alive) = (runtime.spawner(), alive.clone());
        thread::spawn(move || {
            let late: Vec<Handle<()>> = (0..2)
                .map(|_| {
                    let guard = Alive::new(&alive);
                    spawner.spawn(async move { drop(guard) })
                })
                .collect();
            gate.open();
            late
        })
    };
    end(runtime);
    assert_eq!(tasks.iter().filter(|task| !task.is_finished()).count(), 0);
    let children = tasks.into_iter().map(|task| block_on(task).unwrap());
    let late = outside.join().unwrap().into_iter().map(block_on);
    for result in children.chain(late) {
        assert!(result.is_ok() || is_closed(&result), "{result:?}");
    }
    assert_eq!(alive.load(SeqCst), 0);
}

simulate_stalls!(
    a_graceful_end_runs_what_was_accepted,
    (150, 25),
    CALM,
    |_, rng| accepted_is_done(rng, |runtime| {
        runtime
            .shutdown_graceful(Duration::MAX, Duration::MAX)
            .unwrap();
    })
);

/// Several threads end the runtime at once. Whoever comes second must not wait for a ring that
/// nobody owes. The tasks sleep until one of them cancels them.
fn ended_by_two(mut rng: Rng) {
    let runtime = builder(&mut rng).build().unwrap();
    let alive = Arc::new(AtomicUsize::new(0));
    let tasks: Vec<_> = (0..rng.below(4))
        .map(|_| {
            let guard = Alive::new(&alive);
            runtime.spawn(async move {
                let _guard = guard;
                pending::<()>().await
            })
        })
        .collect();
    let spawner = runtime.spawner();
    let other = thread::spawn(move || {
        spawner.close();
        is_closed(&block_on(spawner.spawn(async {})))
    });
    runtime
        .shutdown_graceful(Duration::MAX, Duration::MAX)
        .unwrap();
    assert!(other.join().unwrap(), "it was closed before");
    for task in tasks {
        assert_eq!(block_on(task), Err(JoinError::Cancelled));
    }
    assert_eq!(alive.load(SeqCst), 0);
}

simulate_stalls!(two_threads_can_end_a_runtime, (150, 25), CALM, |_, rng| {
    ended_by_two(rng)
});

/// Once a task was cancelled by the end, no other one gets its place. So a spawn that waits, or
/// comes later, never starts.
fn nobody_slips_in(mut rng: Rng) {
    const PLACES: usize = 2;
    let runtime = builder(&mut rng).limit(PLACES).build().unwrap();
    /// Notes that a task was cancelled.
    struct Gone(Arc<AtomicBool>);
    impl Drop for Gone {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }
    let gone = Arc::new(AtomicBool::new(false));
    let held: Vec<_> = (0..PLACES)
        .map(|_| {
            let guard = Gone(gone.clone());
            runtime.spawn(async move {
                let _guard = guard;
                pending::<()>().await
            })
        })
        .collect();
    let waiting: Vec<_> = (0..2)
        .map(|_| {
            let (spawner, gone) = (runtime.spawner(), gone.clone());
            thread::spawn(move || {
                let started = async move { assert!(!gone.load(SeqCst), "it slipped in") };
                block_on(async { spawner.spawn_wait(started).await.await })
            })
        })
        .collect();
    match rng.below(3) {
        0 => runtime
            .shutdown_graceful(Duration::ZERO, Duration::MAX)
            .unwrap(),
        1 => runtime.shutdown(Duration::MAX).unwrap(),
        _ => runtime.shutdown_background(),
    }
    for waiting in waiting {
        let result = waiting.join().unwrap();
        assert!(is_closed(&result), "{result:?}");
    }
    for task in held {
        assert_eq!(block_on(task), Err(JoinError::Cancelled));
    }
}

simulate_stalls!(
    nobody_gets_the_place_of_a_cancelled_task,
    (200, 25),
    CALM,
    |_, rng| nobody_slips_in(rng)
);

/// The time of a scope ends while the runtime waits. Its tasks are more than one portion, so a task
/// of the runtime itself has to stop the rest.
fn a_scope_ends(world: &World, mut rng: Rng) {
    let runtime = builder(&mut rng).build().unwrap();
    let limits = Limits {
        time: Some(Duration::from_secs(1)),
        ..Limits::default()
    };
    let scope = Scope::new(runtime.spawner(), limits);
    let tasks: Vec<_> = (0..3 + rng.below(4))
        .map(|_| scope.try_spawn(pending::<()>()).unwrap())
        .collect();
    let end = thread::spawn(move || {
        runtime
            .shutdown_graceful(Duration::MAX, Duration::MAX)
            .unwrap();
    });
    world.advance(Duration::from_secs(1));
    end.join().unwrap();
    for task in tasks {
        assert_eq!(block_on(task), Err(JoinError::Late));
    }
}

simulate_stalls!(
    a_scope_ends_during_the_grace,
    (150, 25),
    CALM,
    |world, rng| a_scope_ends(&world, rng)
);

/// After a shutdown in the background everything ends without anybody who waits for it.
fn background(mut rng: Rng) {
    let runtime = builder(&mut rng).build().unwrap();
    let alive = Arc::new(AtomicUsize::new(0));
    let tasks: Vec<_> = (0..1 + rng.below(5))
        .map(|_| {
            let (guard, turns) = (Alive::new(&alive), rng.below(3));
            runtime.spawn(async move {
                let _guard = guard;
                for _ in 0..turns {
                    yield_now().await;
                }
                spawn_local(pending::<()>()).detach();
                pending::<()>().await;
            })
        })
        .collect();
    if rng.below(2) == 0 {
        runtime.shutdown_background();
    } else {
        // From one of its own tasks.
        let spawner = runtime.spawner();
        spawner
            .spawn(async move { runtime.shutdown_background() })
            .detach();
    }
    for task in tasks {
        assert_eq!(block_on(task), Err(JoinError::Cancelled));
    }
    assert_eq!(alive.load(SeqCst), 0);
}

simulate_stalls!(
    a_background_end_leaves_nothing,
    (150, 25),
    CALM,
    |_, rng| background(rng)
);

// Small programs in many orders: the refusal comes at each moment of a worker that goes to sleep.
simulate_stalls!(
    a_worker_that_goes_to_sleep_hears_of_the_end,
    (400, 60),
    CALM,
    |_, mut rng| {
        let runtime = builder(&mut rng).build().unwrap();
        let tasks: Vec<_> = (0..rng.below(3))
            .map(|_| runtime.spawn(yield_now()))
            .collect();
        runtime
            .shutdown_graceful(Duration::MAX, Duration::MAX)
            .unwrap();
        for task in tasks {
            assert_eq!(block_on(task), Ok(()));
        }
    }
);

/// After Ok from outside of the runtime no future of an accepted task may be left. Here a thread
/// outside wakes a sleeping task meanwhile, so it holds the only right to it until it has queued it.
fn woken_from_outside(mut rng: Rng, local: bool, end: fn(Runtime)) {
    let runtime = builder(&mut rng).build().unwrap();
    let alive = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Gate::default());
    let (guard, passed) = (Alive::new(&alive), gate.clone());
    let work = async move {
        let _guard = guard;
        passed.passed().await;
    };
    if local {
        block_on(runtime.spawn(async { spawn_local(work).detach() })).unwrap();
    } else {
        runtime.spawn(work).detach();
    }
    let outside = thread::spawn(move || gate.open());
    end(runtime);
    let left = alive.load(SeqCst);
    outside.join().unwrap();
    assert_eq!(alive.load(SeqCst), 0, "it is destroyed in the end");
    assert_eq!(left, 0, "Ok with a future that is still there");
}

// No worker sees that right, so all of them can leave first. The shutdown waits for the roll.
simulate_stalls!(
    a_shutdown_waits_for_a_task_in_the_hand_of_a_waker,
    (150, 25),
    CALM,
    |_, rng| woken_from_outside(rng, false, |runtime| {
        runtime.shutdown(Duration::MAX).unwrap();
    })
);

// The same after a grace that was too short.
simulate_stalls!(
    an_expired_grace_waits_for_a_task_in_the_hand_of_a_waker,
    (150, 25),
    CALM,
    |_, rng| woken_from_outside(rng, false, |runtime| {
        runtime
            .shutdown_graceful(Duration::ZERO, Duration::MAX)
            .unwrap();
    })
);

// The worker of a local task counts it, and stays until the right has come back.
simulate_stalls!(
    a_worker_waits_for_its_local_task_in_the_hand_of_a_waker,
    (150, 25),
    CALM,
    |_, rng| woken_from_outside(rng, true, |runtime| {
        runtime.shutdown(Duration::MAX).unwrap();
    })
);
