//! Task ownership on every worker backend: results, destruction, capacity,
//! cancellation, panics and shutdown.

use ritsu::runtime::{AbortHandle, Spawner};
use ritsu::Runtime;
use ritsu_stress::adapter::{
    admit, join, outcome, spawn, Handle, Outcome, Place, Refused, CONSTRUCTORS,
};
use ritsu_stress::chaos::{block_on, cut, maybe, pause, until};
use ritsu_stress::harness::{inject, lock, Injected, Tracer};
use ritsu_stress::{note, stress, Ledger, Rng, Token};
use std::{
    collections::HashMap,
    future::{poll_fn, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Poll, Waker},
    time::Duration,
};

/// A value that a task owns. A hostile one panics in its destructor.
struct Cargo {
    token: Token,
    hostile: bool,
}
impl Cargo {
    fn new(ledger: &Ledger, hostile: bool) -> Self {
        Self {
            token: ledger.token(),
            hostile,
        }
    }
    /// Drop it as its owner, who has to expect the panic.
    fn discard(self) {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(self)));
    }
}
impl Drop for Cargo {
    fn drop(&mut self) {
        if self.hostile && !std::thread::panicking() {
            inject();
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Plan {
    Return,
    Yield(usize),
    Forever,
    Panic(usize),
    /// Await a chain of children.
    Nested(usize),
    /// Await a wake from another thread.
    Outside,
    Timer(u64),
    /// Leave a waker behind that is used after the task ended.
    Escape,
}
impl Plan {
    fn random(rng: &mut Rng) -> Self {
        match rng.below(12) {
            0 | 1 => Self::Return,
            2 | 3 => Self::Yield(rng.below(6)),
            4 | 5 => Self::Forever,
            6 => Self::Panic(rng.below(3)),
            7 | 8 => Self::Nested(rng.range(1, 3)),
            9 => Self::Outside,
            10 => Self::Timer(rng.below(200) as u64),
            _ => Self::Escape,
        }
    }
    fn ends(self) -> bool {
        !matches!(self, Self::Forever)
    }
}

/// What the tasks of one runtime share.
#[derive(Clone)]
struct Site {
    spawner: Spawner,
    ledger: Ledger,
    wakers: Arc<Mutex<Vec<Waker>>>,
    outside: std::sync::mpsc::Sender<ritsu::oneshot::Sender<()>>,
}

type Job = Pin<Box<dyn Future<Output = Cargo> + Send>>;

fn job(site: Site, plan: Plan, cargo: Cargo, result: Cargo) -> Job {
    Box::pin(async move {
        match plan {
            Plan::Return => {}
            Plan::Yield(times) => pause(times).await,
            Plan::Forever => std::future::pending().await,
            Plan::Panic(times) => {
                pause(times).await;
                inject();
            }
            Plan::Nested(depth) => {
                let cargo = Cargo::new(&site.ledger, false);
                let inner = if depth == 1 {
                    Plan::Yield(1)
                } else {
                    Plan::Nested(depth - 1)
                };
                let answer = Cargo::new(&site.ledger, false);
                let id = answer.token.id;
                let child = job(site.clone(), inner, cargo, answer);
                if let Ok(child) = spawn(&site.spawner, Place::Any, child) {
                    match join(child).await {
                        Outcome::Done(answer) => assert_eq!(answer.token.id, id),
                        // Only a shutdown stops this child.
                        Outcome::Stopped => std::future::pending().await,
                    }
                }
            }
            Plan::Outside => {
                let (tx, rx) = ritsu::oneshot::channel();
                if site.outside.send(tx).is_ok() {
                    rx.await.expect("the helper answers");
                }
            }
            Plan::Timer(micros) => ritsu::io::sleep(Duration::from_micros(micros)).await,
            Plan::Escape => {
                let mut polls = 0;
                poll_fn(|cx| {
                    lock(&site.wakers).push(cx.waker().clone());
                    polls += 1;
                    if polls == 3 {
                        return Poll::Ready(());
                    }
                    cx.waker().wake_by_ref();
                    Poll::Pending
                })
                .await;
            }
        }
        // If the destructor of a local panics after the result was moved into
        // the return slot, rustc leaks the result. Drop the cargo first.
        drop(cargo);
        result
    })
}

/// An accepted task and what the test knows about it.
struct Started {
    handle: Handle<Cargo>,
    plan: Plan,
    hostile: bool,
    cargo: usize,
    result: usize,
    aborted: bool,
}
impl Started {
    /// Check the outcome. `closing` is true if a shutdown may have stopped it.
    fn finish(self, closing: bool) {
        let must_stop = self.hostile || !self.plan.ends() || matches!(self.plan, Plan::Panic(_));
        match block_on(join(self.handle)) {
            Outcome::Done(value) => {
                assert_eq!(value.token.id, self.result, "a result of another task");
                value.discard();
                assert!(!must_stop, "{:?} cannot succeed", self.plan);
            }
            Outcome::Stopped => {
                assert!(
                    must_stop || self.aborted || closing,
                    "the result of {:?} was lost",
                    self.plan
                );
            }
        }
    }
}

/// None if the task was refused.
fn launch(site: &Site, rng: &mut Rng, workers: usize, closing: bool) -> Option<Started> {
    let plan = Plan::random(rng);
    let hostile = rng.chance(10);
    // An abandoned result that panics must not disturb anyone.
    let cargo = Cargo::new(&site.ledger, hostile);
    let result = Cargo::new(&site.ledger, rng.chance(10));
    let ids = (cargo.token.id, result.token.id);
    let hostile_result = result.hostile;
    let place = match rng.below(4) {
        0 => Place::On(rng.below(workers)),
        1 => Place::Prefer(rng.below(workers)),
        _ => Place::Any,
    };
    let future = job(site.clone(), plan, cargo, result);
    note(|| {
        format!("spawn {plan:?} at {place:?}, hostile {hostile} {hostile_result}, tokens {ids:?}")
    });
    // A refused hostile future panics here, on the caller.
    let result = catch_unwind(AssertUnwindSafe(|| spawn(&site.spawner, place, future)));
    match result {
        Ok(Ok(handle)) => Some(Started {
            handle,
            plan,
            hostile,
            cargo: ids.0,
            result: ids.1,
            aborted: false,
        }),
        Ok(Err(refused)) => {
            assert!(refused == Refused::Full || closing && refused == Refused::Closed);
            assert!(site.ledger.dropped(ids.0) && site.ledger.dropped(ids.1));
            None
        }
        Err(payload) => {
            assert!(hostile || hostile_result, "spawn panicked");
            assert!(payload.is::<Injected>(), "spawn panicked");
            assert!(site.ledger.dropped(ids.0) && site.ledger.dropped(ids.1));
            None
        }
    }
}

/// Spawn, abort, join and forget tasks at random. Return the unfinished ones.
fn churn(site: &Site, rng: &mut Rng, workers: usize, steps: usize, closing: bool) -> Vec<Started> {
    let mut tasks: Vec<Started> = Vec::new();
    let mut rights: Vec<AbortHandle> = Vec::new();
    for _ in 0..steps {
        if rng.chance(55) || tasks.is_empty() {
            tasks.extend(launch(site, rng, workers, closing));
            continue;
        }
        let index = rng.below(tasks.len());
        match rng.below(9) {
            0 | 1 => {
                note(|| format!("abort {}", tasks[index].result));
                tasks[index].handle.abort();
                tasks[index].aborted = true;
            }
            2 => rights.push(tasks[index].handle.abort_handle()),
            3 => rights.push(tasks[index].handle.compact_abort_handle()),
            4 if !rights.is_empty() => {
                // The rights are not tracked by task, so all may be stopped.
                note(|| "use a separate abort right".into());
                rights.swap_remove(rng.below(rights.len())).abort();
                tasks.iter_mut().for_each(|task| task.aborted = true);
            }
            5 => {
                note(|| format!("drop handle {}", tasks[index].result));
                drop(tasks.swap_remove(index));
            }
            6 => {
                // Give up waiting, then use the same handle again later.
                let handle = &mut tasks[index].handle;
                let polls = rng.below(3);
                if let Some(result) = block_on(cut(handle, polls)) {
                    let task = tasks.swap_remove(index);
                    let result = outcome(result);
                    let stopped = matches!(result, Outcome::Stopped);
                    if let Outcome::Done(value) = result {
                        value.discard();
                    }
                    assert!(
                        !stopped
                            || task.aborted
                            || task.hostile
                            || closing
                            || matches!(task.plan, Plan::Panic(_)),
                        "the result of {:?} was lost",
                        task.plan
                    );
                }
            }
            _ => {
                let mut task = tasks.swap_remove(index);
                if !task.plan.ends() {
                    task.handle.abort();
                    task.aborted = true;
                }
                note(|| format!("join {}", task.result));
                task.finish(closing);
            }
        }
    }
    if rng.chance(50) {
        let wakers = std::mem::take(&mut *lock(&site.wakers));
        wakers.iter().for_each(Waker::wake_by_ref);
    }
    tasks
}

/// Every worker must accept exactly its capacity again.
fn check_capacity(spawner: &Spawner, workers: usize, capacity: usize) {
    let gate = ritsu::primitives::ManualResetEvent::new(false);
    let mut tasks = Vec::new();
    for worker in 0..workers {
        for _ in 0..capacity {
            // Capacity returns asynchronously after a drop or an abort.
            until(|| match spawn(spawner, Place::On(worker), gate.wait()) {
                Ok(task) => {
                    tasks.push(task);
                    true
                }
                Err(error) => {
                    assert_eq!(error, Refused::Full);
                    false
                }
            });
        }
        let extra = spawn(spawner, Place::On(worker), async {});
        assert_eq!(extra.err(), Some(Refused::Full), "capacity grew");
    }
    let invalid = spawn(spawner, Place::On(workers), async {});
    assert_eq!(invalid.err(), Some(Refused::InvalidWorker));
    gate.set();
    for task in tasks {
        assert_eq!(block_on(join(task)), Outcome::Done(()));
    }
}

/// Run the case on every backend. The helper thread answers `Plan::Outside`.
fn each_backend(rng: &mut Rng, case: impl Fn(&mut Rng, Runtime, &Site, usize, usize)) {
    for &(name, make) in CONSTRUCTORS {
        let mut rng = rng.fork();
        let (workers, capacity) = (rng.range(1, 3), rng.range(1, 6));
        note(|| format!("Runtime::{name} with {workers} workers, capacity {capacity}"));
        let runtime = make(workers, capacity).unwrap();
        let (outside, requests) = std::sync::mpsc::channel();
        let helper = std::thread::spawn(move || {
            for reply in requests {
                // The task may be gone.
                let _ = ritsu::oneshot::Sender::send(reply, ());
            }
        });
        let site = Site {
            spawner: runtime.spawner(),
            ledger: Ledger::new(),
            wakers: Arc::default(),
            outside,
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            case(&mut rng, runtime, &site, workers, capacity)
        }));
        if let Err(payload) = result {
            eprintln!("failed on Runtime::{name} with {workers} workers, capacity {capacity}");
            std::panic::resume_unwind(payload);
        }
        // Late wakes of finished tasks are harmless.
        lock(&site.wakers).drain(..).for_each(Waker::wake);
        site.ledger.verify();
        drop(site);
        helper.join().unwrap();
    }
}

#[test]
fn churn_returns_capacity() {
    stress("churn_returns_capacity", |rng| {
        each_backend(rng, |rng, runtime, site, workers, capacity| {
            let threads = rng.range(1, 3);
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    let mut rng = rng.fork();
                    let steps = rng.range(10, 60);
                    let tracer = Tracer::current();
                    scope.spawn(move || {
                        tracer.enter();
                        for mut task in churn(site, &mut rng, workers, steps, false) {
                            if !task.plan.ends() {
                                task.handle.abort();
                                task.aborted = true;
                            }
                            task.finish(false);
                        }
                    });
                }
            });
            check_capacity(&site.spawner, workers, capacity);
            runtime.shutdown();
        });
    });
}

#[test]
fn shutdown_with_live_tasks() {
    stress("shutdown_with_live_tasks", |rng| {
        each_backend(rng, |rng, runtime, site, workers, _| {
            let mut tasks = Vec::new();
            std::thread::scope(|scope| {
                let spawners: Vec<_> = (0..rng.range(1, 3))
                    .map(|_| {
                        let mut rng = rng.fork();
                        let steps = rng.range(5, 40);
                        let tracer = Tracer::current();
                        scope.spawn(move || {
                            tracer.enter();
                            churn(site, &mut rng, workers, steps, true)
                        })
                    })
                    .collect();
                std::thread::sleep(Duration::from_micros(rng.below(400) as u64));
                if rng.chance(50) {
                    runtime.shutdown();
                } else {
                    drop(runtime);
                }
                for thread in spawners {
                    tasks.extend(thread.join().unwrap());
                }
            });
            let refused = spawn(&site.spawner, Place::Any, async {});
            assert_eq!(refused.err(), Some(Refused::Closed));
            for task in &tasks {
                assert!(
                    site.ledger.dropped(task.cargo),
                    "{:?} survived the shutdown",
                    task.plan
                );
            }
            for task in tasks {
                if rng.chance(70) {
                    task.finish(true);
                }
            }
        });
    });
}

#[test]
fn shutdown_from_a_task() {
    stress("shutdown_from_a_task", |rng| {
        each_backend(rng, |rng, runtime, site, workers, _| {
            let steps = rng.below(10);
            let tasks = churn(site, rng, workers, steps, true);
            let shared = Arc::new(Mutex::new(Some(runtime)));
            let place = Place::On(rng.below(workers));
            let closer = {
                let shared = shared.clone();
                let polls = rng.below(3);
                spawn(&site.spawner, place, async move {
                    pause(polls).await;
                    let runtime = lock(&shared).take().unwrap();
                    runtime.shutdown();
                })
            };
            match closer {
                Ok(closer) => drop(block_on(join(closer))),
                Err(_) => drop(lock(&shared).take()),
            }
            // A shutdown before the task ran would leave the runtime here.
            drop(lock(&shared).take());
            for task in tasks {
                task.finish(true);
            }
            // The worker that ran the shutdown is not joined by anyone.
            until(|| site.ledger.alive().is_empty());
        });
    });
}

#[test]
fn collections_keep_every_result() {
    stress("collections_keep_every_result", |rng| {
        each_backend(rng, |rng, runtime, site, _, _| {
            let mut set = runtime.join_set();
            let mut group = runtime.group();
            let mut expected = HashMap::new();
            let mut order = std::collections::VecDeque::new();
            for _ in 0..rng.range(5, 50) {
                let action = rng.below(8);
                let plan = match Plan::random(rng) {
                    Plan::Forever => Plan::Yield(3),
                    plan => plan,
                };
                let panics = matches!(plan, Plan::Panic(_));
                let result = Cargo::new(&site.ledger, rng.chance(10));
                let id = result.token.id;
                let cargo = Cargo::new(&site.ledger, false);
                let mut future = Some(job(site.clone(), plan, cargo, result));
                if action > 4 {
                    // Not spawned in this round.
                    guarded(|| future = None);
                }
                match action {
                    0..=2 => {
                        // A refused future comes back. Drop it inside the guard.
                        if let Some(Some(key)) = guarded(|| set.spawn(future.take().unwrap()).ok())
                        {
                            let abort = rng.chance(20);
                            if abort {
                                set.abort_handle(key).unwrap().abort();
                            }
                            expected.insert(key, (id, panics || abort));
                        }
                    }
                    3 | 4 => {
                        if let Some(Some(())) = guarded(|| group.spawn(future.take().unwrap()).ok())
                        {
                            order.push_back((id, panics));
                        }
                    }
                    5 | 6 => {
                        let Some(Some((key, result))) = block_on(maybe(rng, set.join_next()))
                        else {
                            continue;
                        };
                        let (id, may_stop) = expected.remove(&key).expect("an unknown key");
                        match outcome(result) {
                            Outcome::Done(value) => {
                                assert_eq!(value.token.id, id);
                                value.discard();
                            }
                            Outcome::Stopped => assert!(may_stop, "a set result was lost"),
                        }
                    }
                    _ => {
                        let Some(Some(result)) = block_on(maybe(rng, group.join_next())) else {
                            continue;
                        };
                        let (id, may_stop) = order.pop_front().expect("an unknown child");
                        match outcome(result) {
                            Outcome::Done(value) => {
                                assert_eq!(value.token.id, id, "group order");
                                value.discard();
                            }
                            Outcome::Stopped => assert!(may_stop, "a group result was lost"),
                        }
                    }
                }
                assert_eq!((set.len(), group.len()), (expected.len(), order.len()));
            }
            if rng.chance(50) {
                while let Some((key, result)) = block_on(set.join_next()) {
                    let (_, may_stop) = expected.remove(&key).expect("an unknown key");
                    match outcome(result) {
                        Outcome::Done(value) => value.discard(),
                        Outcome::Stopped => assert!(may_stop, "a set result was lost"),
                    }
                }
                assert!(expected.is_empty(), "the set forgot tasks");
                let results = block_on(group.join_all());
                assert_eq!(results.len(), order.len());
                for result in results {
                    if let Outcome::Done(value) = outcome(result) {
                        value.discard();
                    }
                }
            } else {
                drop((set, group));
            }
            runtime.shutdown();
        });
    });
}

/// Tasks that always wake themselves may not keep a worker from admitting,
/// waking, timing or stopping others.
#[test]
fn busy_workers_serve_everyone() {
    stress("busy_workers_serve_everyone", |rng| {
        each_backend(rng, |rng, runtime, site, workers, capacity| {
            let mut spinners = Vec::new();
            for worker in 0..workers {
                for _ in 1..capacity {
                    let spin = async { pause(usize::MAX).await };
                    spinners.push(spawn(&site.spawner, Place::On(worker), spin).unwrap());
                }
            }
            for _ in 0..rng.range(1, 12) {
                let worker = rng.below(workers);
                let (tx, rx) = ritsu::oneshot::channel();
                let mut timed = None;
                let mut outside = Some(async move { rx.await.is_ok() });
                if rng.chance(50) {
                    outside = None;
                    let time = Duration::from_micros(rng.below(300) as u64);
                    timed = Some(ritsu::io::sleep(time));
                }
                let mut task = None;
                until(|| {
                    // The previous task may still hold the last slot.
                    let (gate, time) = (outside.take(), timed.take());
                    let future = async move {
                        match (gate, time) {
                            (Some(gate), _) => gate.await,
                            (_, Some(time)) => {
                                time.await;
                                true
                            }
                            _ => true,
                        }
                    };
                    task = spawn(&site.spawner, Place::On(worker), future).ok();
                    task.is_some()
                });
                let _ = tx.send(());
                match block_on(join(task.unwrap())) {
                    Outcome::Done(_) => {}
                    Outcome::Stopped => panic!("a task was lost"),
                }
                if rng.chance(30) && !spinners.is_empty() {
                    let spinner = spinners.swap_remove(rng.below(spinners.len()));
                    spinner.abort();
                    assert_eq!(block_on(join(spinner)), Outcome::Stopped);
                }
            }
            if rng.chance(50) {
                drop(spinners);
                check_capacity(&site.spawner, workers, capacity);
            }
            runtime.shutdown();
        });
    });
}

/// Run a spawn that may drop a refused hostile future, which panics here.
fn guarded<T>(spawn: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(spawn)) {
        Ok(value) => Some(value),
        Err(payload) if payload.is::<Injected>() => None,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// Producers and consumers of tasks on different runtimes keep waking each
/// other. A lost wake or a stranded job hangs.
#[test]
fn cross_runtime_ping_pong() {
    stress("cross_runtime_ping_pong", |rng| {
        let pick = |rng: &mut Rng| CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
        let ((left_name, left), (right_name, right)) = (pick(rng), pick(rng));
        note(|| format!("{left_name} with {right_name}"));
        let left = left(rng.range(1, 3), 8).unwrap();
        let right = right(rng.range(1, 3), 8).unwrap();
        let (a, b) = (left.spawner(), right.spawner());
        let rounds = rng.range(1, 40);
        let total: usize = block_on(async {
            let mut tasks = Vec::new();
            for _ in 0..rng.range(1, 6) {
                let b = b.clone();
                tasks.push(
                    admit(&a, move || {
                        let b = b.clone();
                        async move {
                            let mut sum = 0;
                            for value in 0..rounds {
                                match join(admit(&b, move || async move { value }).await).await {
                                    Outcome::Done(value) => sum += value,
                                    Outcome::Stopped => panic!("a child was lost"),
                                }
                            }
                            sum
                        }
                    })
                    .await,
                );
            }
            let mut total = 0;
            let count = tasks.len();
            for task in tasks {
                match join(task).await {
                    Outcome::Done(sum) => total += sum,
                    Outcome::Stopped => panic!("a parent was lost"),
                }
            }
            total / count
        });
        assert_eq!(total, rounds * (rounds - 1) / 2);
        left.shutdown();
        right.shutdown();
    });
}
