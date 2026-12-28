//! The time limit of a scope with the whole runtime in a simulated world. Shuttle chooses the
//! order of all threads, and one of them moves the clock.
#![cfg(not(miri))]
use ritsu_check::{
    sim::{Faults, World},
    simulate, simulate_stalls, Rng,
};
use ritsu_core_shuttle::{
    local::spawn_local,
    room::NoRoom,
    runtime::{block_on, Builder, Spawner},
    scope::{Limits, Scope},
    source::sleep,
    task::JoinError,
};
use shuttle::thread;
use std::{
    future::pending,
    // Shuttle does not switch here.
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    time::Duration,
};

const CALM: Faults = Faults {
    late: 0,
    repeated: 0,
    lost: 0,
    spurious: 0,
    short: 0,
};

fn ms(count: usize) -> Duration {
    Duration::from_millis(count as u64)
}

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

/// What a task does in its scope.
#[derive(Clone, Copy)]
enum Work {
    Sleep(Duration),
    Forever,
    /// A detached child that waits forever. Nobody but the scope can end it.
    Child,
    Local,
}

async fn run(work: Work, alive: Arc<AtomicUsize>) {
    let _alive = Alive::new(&alive);
    let guard = Alive::new(&alive);
    let endless = async move {
        let _guard = guard;
        pending::<()>().await;
    };
    match work {
        Work::Sleep(time) => sleep(time).await,
        Work::Forever => endless.await,
        Work::Child => Spawner::current().unwrap().spawn(endless).detach(),
        Work::Local => spawn_local(endless).detach(),
    }
}

// Tasks start before, around and after the end of the scope, from outside and from inside. None
// is stopped early, none is left, and nobody waits forever.
fn program(world: &World, mut rng: Rng) {
    let runtime = Builder::new(1 + rng.below(3)).watch(None).build().unwrap();
    let limit = ms(2 + rng.below(6));
    let limits = Limits {
        tasks: (rng.below(2) == 0).then(|| 1 + rng.below(3)),
        time: Some(limit),
        ..Limits::default()
    };
    let begin = world.now();
    let scope = Scope::new(runtime.spawner(), limits);
    let alive = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let clock = {
        let (world, done) = (world.clone(), done.clone());
        thread::spawn(move || {
            for step in 0.. {
                if done.load(SeqCst) {
                    return;
                }
                assert!(step < 20_000, "somebody waits forever");
                world.advance_to_next();
                thread::yield_now();
            }
        })
    };
    // Not of the scope, and longer than it.
    let free = runtime.spawn(sleep(limit + ms(3)));

    let count = 1 + rng.below(6);
    let mut waits = Vec::new();
    for _ in 0..count {
        let work = match rng.below(5) {
            0 | 1 => Work::Sleep(ms(rng.below(9))),
            2 => Work::Forever,
            3 => Work::Child,
            _ => Work::Local,
        };
        let (scope, alive, world) = (scope.clone(), alive.clone(), world.clone());
        let pause = ms(rng.below(5));
        let by_hand = rng.below(4) == 0;
        waits.push(runtime.spawn(async move {
            if !pause.is_zero() {
                sleep(pause).await;
            }
            let over = || world.now() >= begin + limit;
            let Ok(permit) = scope.reserve().await.map_err(|error| {
                assert_eq!(error, NoRoom::Late);
                assert!(over(), "refused early");
            }) else {
                return;
            };
            let task = permit.spawn(run(work, alive));
            if by_hand {
                let abort = task.abort_handle();
                Spawner::current()
                    .unwrap()
                    .spawn(async move { abort.abort() })
                    .detach();
            }
            match task.await {
                Ok(()) => assert!(!matches!(work, Work::Forever), "nothing ends it"),
                Err(JoinError::Cancelled) => assert!(by_hand, "nobody aborted it"),
                Err(error) => {
                    assert_eq!(error, JoinError::Late);
                    assert!(over(), "stopped early");
                }
            }
        }));
    }
    for wait in waits {
        block_on(wait).unwrap();
    }
    block_on(scope.over());
    assert!(world.now() >= begin + limit);
    assert!(scope.try_spawn(async {}).is_err());
    assert_eq!(block_on(scope.reserve()).err(), Some(NoRoom::Late));
    while !scope.overdue().is_empty() {
        thread::yield_now();
    }
    assert_eq!(alive.load(SeqCst), 0, "a task was left");
    block_on(free).unwrap();
    done.store(true, SeqCst);
    clock.join().unwrap();
}

simulate!(
    a_scope_ends_all_its_tasks_at_its_time,
    (80, 15),
    CALM,
    |world, rng| program(&world, rng)
);
simulate_stalls!(
    a_scope_ends_all_its_tasks_with_stalls,
    (40, 8),
    CALM,
    |world, rng| program(&world, rng)
);
