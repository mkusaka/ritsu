//! The whole scheduler in random orders. Shuttle chooses every switch between
//! threads from a seed, so a failure can be repeated. The watcher is off, because it
//! would find a task whose wake was lost.
#![cfg(not(miri))]
use ritsu_core_shuttle::{
    runtime::{block_on, Builder, Spawner},
    task::{Handle, JoinError},
};
use shuttle::{
    scheduler::{PctScheduler, RandomScheduler},
    sync::Mutex,
    thread, Config, FailurePersistence, Runner,
};
use std::{
    future::poll_fn,
    // Shuttle does not switch here, and Waker needs this Arc.
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    task::{Poll, Waker},
};

struct Rng(u64);
impl Rng {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % limit as u64) as usize
    }
}

fn explore(name: &str, seeds: u64, orders: usize, test: fn(u64)) {
    let scale = std::env::var("RITSU_CHECK_SCALE").map_or(1, |text| text.parse().unwrap());
    let one = std::env::var("RITSU_CHECK_SEED").ok();
    let one: Option<u64> = one.map(|text| text.parse().unwrap());
    for seed in one.map_or(0..seeds * scale, |seed| seed..seed + 1) {
        let run = std::panic::catch_unwind(|| {
            let mut config = Config::new();
            config.failure_persistence = FailurePersistence::None;
            config.silence_warnings = true;
            config.stack_size = 0x20000;
            config.max_steps = shuttle::MaxSteps::FailAfter(200_000);
            if seed % 2 == 0 {
                let order = RandomScheduler::new_from_seed(seed, orders);
                Runner::new(order, config).run(move || test(seed));
            } else {
                let order = PctScheduler::new_from_seed(seed, 4, orders);
                Runner::new(order, config).run(move || test(seed));
            }
        });
        if let Err(panic) = run {
            println!("repeat with RITSU_CHECK_SEED={seed} and the test {name}");
            std::panic::resume_unwind(panic);
        }
    }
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

/// Everybody waits until it is open.
struct Gate(Mutex<(bool, Vec<Waker>)>);
impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new((false, Vec::new()))))
    }
    fn open(&self) {
        let wakers = {
            let mut state = self.0.lock().unwrap();
            state.0 = true;
            std::mem::take(&mut state.1)
        };
        wakers.into_iter().for_each(Waker::wake);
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

// A tree of tasks that spawn, yield, wait for each other, cancel and detach. Every one
// has to end, and every future has to be destroyed.
fn tree(seed: u64) {
    let mut rng = Rng(seed);
    let workers = 1 + rng.below(3);
    let runtime = Builder::new(workers).watch(false).build().unwrap();
    let alive = Arc::new(AtomicUsize::new(0));
    let count = 1 + rng.below(4);
    let mut roots = Vec::new();
    let mut gates = Vec::new();
    for _ in 0..count {
        let gate = Gate::new();
        gates.push(gate.clone());
        let (steps, seed) = (rng.below(4), rng.below(1 << 20) as u64);
        let guard = Alive::new(&alive);
        let alive = alive.clone();
        roots.push(runtime.spawn(async move {
            let _guard = guard;
            let mut rng = Rng(seed);
            let mut children: Vec<Handle<usize>> = Vec::new();
            for _ in 0..steps {
                match rng.below(5) {
                    0 => yield_now().await,
                    1 => gate.passed().await,
                    2 => drop(children.pop()),
                    3 => {
                        if let Some(child) = children.pop() {
                            assert_eq!(child.await.unwrap(), 7);
                        }
                    }
                    _ => {
                        let guard = Alive::new(&alive);
                        let gate = gate.clone();
                        let turns = rng.below(3);
                        children.push(Spawner::current().unwrap().spawn(async move {
                            let _guard = guard;
                            for _ in 0..turns {
                                yield_now().await;
                            }
                            gate.passed().await;
                            7
                        }));
                    }
                }
            }
            for child in children {
                assert_eq!(child.await.unwrap(), 7);
            }
        }));
    }
    let opener = thread::spawn(move || gates.iter().for_each(|gate| gate.open()));
    block_on(async {
        for root in roots {
            root.await.unwrap();
        }
    });
    opener.join().unwrap();
    drop(runtime);
    assert_eq!(alive.load(SeqCst), 0);
}

#[test]
fn every_task_of_a_tree_ends() {
    explore("every_task_of_a_tree_ends", 200, 25, tree);
}

// Wakes, spawns and cancellations from outside while the workers end.
fn closing(seed: u64) {
    let mut rng = Rng(seed);
    let runtime = Builder::new(1 + rng.below(3)).watch(false).build().unwrap();
    let alive = Arc::new(AtomicUsize::new(0));
    let spawner = runtime.spawner();
    let gates: Vec<_> = (0..3).map(|_| Gate::new()).collect();
    let mut tasks = Vec::new();
    for gate in &gates {
        let (guard, gate) = (Alive::new(&alive), gate.clone());
        let turns = rng.below(3);
        tasks.push(runtime.spawn(async move {
            let _guard = guard;
            for _ in 0..turns {
                yield_now().await;
            }
            gate.passed().await;
        }));
    }
    let late = Alive::new(&alive);
    let other = thread::spawn(move || {
        gates.iter().for_each(|gate| gate.open());
        spawner.spawn(async move {
            let _late = late;
            std::future::pending::<()>().await
        })
    });
    drop(runtime);
    let late = other.join().unwrap();
    assert!(matches!(block_on(late), Err(JoinError::Cancelled)));
    for task in tasks {
        // It ended or it was cancelled. Both have to be reported.
        let _ = block_on(task);
    }
    assert_eq!(alive.load(SeqCst), 0);
}

#[test]
fn nothing_is_left_when_the_workers_end() {
    explore("nothing_is_left_when_the_workers_end", 200, 25, closing);
}

#[test]
fn a_seed_repeats_the_run() {
    fn trace(seed: u64) -> Vec<usize> {
        static TRACE: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
        TRACE.lock().unwrap().clear();
        let mut config = Config::new();
        config.failure_persistence = FailurePersistence::None;
        Runner::new(RandomScheduler::new_from_seed(seed, 3), config).run(|| {
            let runtime = Builder::new(3).watch(false).build().unwrap();
            let tasks: Vec<_> = (0..4)
                .map(|id| {
                    runtime.spawn(async move {
                        for _ in 0..3 {
                            TRACE.lock().unwrap().push(id);
                            yield_now().await;
                        }
                    })
                })
                .collect();
            block_on(async {
                for task in tasks {
                    task.await.unwrap();
                }
            });
        });
        TRACE.lock().unwrap().clone()
    }
    assert_eq!(trace(5), trace(5));
    assert!((0..20).any(|seed| trace(seed) != trace(5)));
}
