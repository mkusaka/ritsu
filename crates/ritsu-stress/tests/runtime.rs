//! Task ownership with and without work stealing: results, destruction, capacity,
//! cancellation, panics and shutdown.

use ritsu::runtime::{AbortHandle, Spawner};
use ritsu::Runtime;
use ritsu_stress::adapter::{
    admit, join, outcome, rejected_future, spawn, try_spawn, Handle, Outcome, Place, Refused,
    CONSTRUCTORS,
};
use ritsu_stress::chaos::{block_on, cut, maybe, pause, until};
use ritsu_stress::harness::{inject, inject_token, lock, Injected, Tracer};
use ritsu_stress::{note, stress, Ledger, Rng, Token};
use std::{
    collections::{BTreeSet, HashMap},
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
    outside: std::sync::mpsc::Sender<ritsu::channel::oneshot::Sender<()>>,
    /// Results of jobs that were polled, and of those that got to the end.
    begun: Arc<Mutex<BTreeSet<usize>>>,
    ended: Arc<Mutex<BTreeSet<usize>>>,
    /// Detached jobs that nobody stops.
    detached: Arc<Mutex<Vec<Expect>>>,
}

type Job = Pin<Box<dyn Future<Output = Cargo> + Send>>;

/// `boom` is the payload of a planned panic.
fn job(site: Site, plan: Plan, cargo: Cargo, result: Cargo, boom: Option<Token>) -> Job {
    Box::pin(async move {
        let id = result.token.id;
        lock(&site.begun).insert(id);
        match plan {
            Plan::Return => {}
            Plan::Yield(times) => pause(times).await,
            Plan::Forever => std::future::pending().await,
            Plan::Panic(times) => {
                pause(times).await;
                lock(&site.ended).insert(id);
                inject_token(boom.expect("a planned panic has a payload"));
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
                let child = job(site.clone(), inner, cargo, answer, None);
                if let Ok(child) = spawn(&site.spawner, Place::Any, child) {
                    match join(child).await {
                        Outcome::Done(answer) => assert_eq!(answer.token.id, id),
                        // Only a shutdown stops this child.
                        Outcome::Cancelled => std::future::pending().await,
                        Outcome::Panicked(payload) => std::panic::resume_unwind(payload),
                    }
                }
            }
            Plan::Outside => {
                let (tx, rx) = ritsu::channel::oneshot::channel();
                if site.outside.send(tx).is_ok() {
                    rx.await.expect("the helper answers");
                }
            }
            Plan::Timer(micros) => ritsu::time::sleep(Duration::from_micros(micros)).await,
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
        lock(&site.ended).insert(id);
        drop(cargo);
        result
    })
}

/// What the test knows about a job.
#[derive(Clone, Copy, Debug)]
struct Expect {
    plan: Plan,
    hostile: bool,
    hostile_result: bool,
    cargo: usize,
    result: usize,
    boom: Option<usize>,
    aborted: bool,
}
impl Expect {
    /// Build a job together with its description.
    fn job(site: &Site, plan: Plan, hostile: bool, hostile_result: bool) -> (Self, Job) {
        let cargo = Cargo::new(&site.ledger, hostile);
        let result = Cargo::new(&site.ledger, hostile_result);
        let boom = matches!(plan, Plan::Panic(_)).then(|| site.ledger.token());
        let expect = Self {
            plan,
            hostile,
            hostile_result,
            cargo: cargo.token.id,
            result: result.token.id,
            boom: boom.as_ref().map(|token| token.id),
            aborted: false,
        };
        (expect, job(site.clone(), plan, cargo, result, boom))
    }
    /// Check an outcome. `closing` is true if a shutdown may have stopped it.
    fn judge(&self, outcome: Outcome<Cargo>, closing: bool) {
        let stopped = self.aborted || closing;
        match outcome {
            Outcome::Done(value) => {
                assert_eq!(value.token.id, self.result, "a result of another task");
                value.discard();
                let may_succeed = !self.hostile && self.boom.is_none() && self.plan.ends();
                assert!(may_succeed, "{self:?} cannot succeed");
            }
            Outcome::Cancelled => {
                assert!(stopped, "{self:?} was cancelled by nobody");
                let quiet = !self.hostile && !self.hostile_result;
                assert!(quiet, "a panicking destructor of {self:?} was not reported");
            }
            Outcome::Panicked(payload) => match payload.downcast::<Injected>() {
                // An assertion inside the job.
                Err(payload) => std::panic::resume_unwind(payload),
                Ok(injected) => match injected.0 {
                    Some(token) => assert_eq!(Some(token.id), self.boom, "another payload"),
                    None => {
                        let thrown = self.hostile || self.hostile_result && stopped;
                        assert!(thrown, "{self:?} has no panicking destructor");
                    }
                },
            },
        }
    }
}

struct Started {
    handle: Handle<Cargo>,
    expect: Expect,
}
impl Started {
    fn finish(self, closing: bool) {
        self.expect.judge(block_on(join(self.handle)), closing);
    }
    fn abort(&mut self) {
        self.handle.abort();
        self.expect.aborted = true;
    }
}

fn address(job: &Job) -> *const () {
    std::ptr::from_ref(&**job).cast()
}

/// A refused job comes back unchanged and was never polled.
fn check_refusal(site: &Site, expect: &Expect, before: *const (), job: Job) {
    assert_eq!(address(&job), before, "another future came back");
    assert!(!lock(&site.begun).contains(&expect.result), "polled");
    assert!(!site.ledger.dropped(expect.cargo) && !site.ledger.dropped(expect.result));
    let quiet = catch_unwind(AssertUnwindSafe(|| drop(job))).is_ok();
    assert_eq!(quiet, !expect.hostile && !expect.hostile_result);
    assert!(site.ledger.dropped(expect.cargo) && site.ledger.dropped(expect.result));
}

/// None if the task was refused.
fn launch(site: &Site, rng: &mut Rng, workers: usize, closing: bool) -> Option<Started> {
    // An abandoned result that panics must not disturb anyone.
    let (expect, job) = Expect::job(site, Plan::random(rng), rng.chance(10), rng.chance(10));
    let place = match rng.below(4) {
        0 => Place::On(rng.below(workers)),
        1 => Place::Prefer(rng.below(workers)),
        _ => Place::Any,
    };
    note(|| format!("spawn at {place:?}: {expect:?}"));
    let before = address(&job);
    match try_spawn(&site.spawner, place, job) {
        Ok(handle) => Some(Started { handle, expect }),
        Err((refused, job)) => {
            assert!(refused == Refused::Full || closing && refused == Refused::Closed);
            check_refusal(site, &expect, before, job);
            None
        }
    }
}

/// Spawn, abort, join and forget tasks at random. Return the unfinished ones.
fn churn(site: &Site, rng: &mut Rng, workers: usize, steps: usize, closing: bool) -> Vec<Started> {
    let mut tasks: Vec<Started> = Vec::new();
    let mut rights: Vec<(usize, AbortHandle)> = Vec::new();
    for _ in 0..steps {
        if rng.chance(55) || tasks.is_empty() {
            tasks.extend(launch(site, rng, workers, closing));
            continue;
        }
        let index = rng.below(tasks.len());
        match rng.below(9) {
            0 | 1 => {
                note(|| format!("abort {}", tasks[index].expect.result));
                tasks[index].abort();
            }
            2 | 3 => {
                let task = &mut tasks[index];
                let right = if rng.chance(50) {
                    task.handle.abort_handle()
                } else {
                    task.handle.compact_abort_handle()
                };
                rights.push((task.expect.result, right));
            }
            4 if !rights.is_empty() => {
                let (id, right) = rights.swap_remove(rng.below(rights.len()));
                note(|| format!("use a separate abort right of {id}"));
                lock(&site.detached).retain(|expect| expect.result != id);
                let mut task = tasks.iter_mut().find(|task| task.expect.result == id);
                if let Some(task) = &mut task {
                    task.expect.aborted = true;
                }
                right.abort();
            }
            5 => {
                let task = tasks.swap_remove(index);
                let detach = rng.chance(60);
                note(|| format!("release {}, detach {detach}", task.expect.result));
                if !detach {
                    drop(task);
                } else if task.expect.plan.ends() {
                    if !task.expect.aborted {
                        lock(&site.detached).push(task.expect);
                    }
                    task.handle.detach();
                } else {
                    // Only this right can stop it now.
                    let right = task.handle.abort_handle();
                    task.handle.detach();
                    right.abort();
                }
            }
            6 => {
                // Give up waiting, then use the same handle again later.
                let polls = rng.below(3);
                if let Some(result) = block_on(cut(&mut tasks[index].handle, polls)) {
                    let task = tasks.swap_remove(index);
                    task.expect.judge(outcome(result), closing);
                }
            }
            _ => {
                let mut task = tasks.swap_remove(index);
                if !task.expect.plan.ends() {
                    task.abort();
                }
                note(|| format!("join {}", task.expect.result));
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

/// The runtime must accept exactly its full shared capacity again.
fn check_capacity(spawner: &Spawner, workers: usize, capacity: usize) {
    let gate = ritsu::sync::ManualResetEvent::new(false);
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
    }
    for worker in 0..workers {
        let extra = spawn(spawner, Place::On(worker), async {});
        assert_eq!(extra.err(), Some(Refused::Full), "capacity grew");
    }
    let invalid = spawn(spawner, Place::On(workers), async {});
    assert_eq!(invalid.err(), Some(Refused::InvalidWorker));
    gate.set();
    for task in tasks {
        block_on(join(task)).expect("a probe failed");
    }
}

/// Run the case on every configuration. The helper thread answers `Plan::Outside`.
fn each_runtime(rng: &mut Rng, case: impl Fn(&mut Rng, Runtime, &Site, usize, usize)) {
    for &(name, make) in CONSTRUCTORS {
        let mut rng = rng.fork();
        let (workers, capacity) = (rng.range(1, 3), rng.range(1, 6));
        note(|| format!("Runtime::{name} with {workers} workers, capacity {capacity}"));
        let runtime = make(workers, capacity).unwrap();
        let (outside, requests) = std::sync::mpsc::channel();
        let helper = std::thread::spawn(move || {
            for reply in requests {
                // The task may be gone.
                let _ = ritsu::channel::oneshot::Sender::send(reply, ());
            }
        });
        let site = Site {
            spawner: runtime.spawner(),
            ledger: Ledger::new(),
            wakers: Arc::default(),
            outside,
            begun: Arc::default(),
            ended: Arc::default(),
            detached: Arc::default(),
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
        each_runtime(rng, |rng, runtime, site, workers, capacity| {
            let threads = rng.range(1, 3);
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    let mut rng = rng.fork();
                    let steps = rng.range(10, 60);
                    let tracer = Tracer::current();
                    scope.spawn(move || {
                        tracer.enter();
                        for mut task in churn(site, &mut rng, workers, steps, false) {
                            if !task.expect.plan.ends() {
                                task.abort();
                            }
                            task.finish(false);
                        }
                    });
                }
            });
            note(|| "check the capacity".into());
            check_capacity(&site.spawner, workers, capacity);
            // All slots were free, so every detached job has ended.
            for expect in lock(&site.detached).drain(..) {
                let ended = lock(&site.ended).contains(&expect.result);
                assert!(ended, "detached {expect:?} did not run to its end");
                note(|| format!("wait for the output of {}", expect.result));
                until(|| site.ledger.dropped(expect.result));
                until(|| expect.boom.is_none_or(|id| site.ledger.dropped(id)));
            }
            runtime.shutdown();
        });
    });
}

#[test]
fn shutdown_with_live_tasks() {
    stress("shutdown_with_live_tasks", |rng| {
        each_runtime(rng, |rng, runtime, site, workers, _| {
            let mut tasks = Vec::new();
            let joined_outside = std::thread::scope(|scope| {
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
                let joined_outside = rng.chance(50);
                if joined_outside {
                    runtime.shutdown();
                } else {
                    drop(runtime);
                }
                for thread in spawners {
                    tasks.extend(thread.join().unwrap());
                }
                joined_outside
            });
            let refused = spawn(&site.spawner, Place::Any, async {});
            assert_eq!(refused.err(), Some(Refused::Closed));
            if joined_outside {
                for task in &tasks {
                    assert!(
                        site.ledger.dropped(task.expect.cargo),
                        "{:?} survived the shutdown",
                        task.expect
                    );
                }
            }
            for task in tasks {
                if rng.chance(70) {
                    task.finish(true);
                }
            }
            // Drop joins workers, not outside threads already delivering a wake.
            // The watchdog still bounds eventual cleanup and the ledger checks it exactly once.
            if !joined_outside {
                until(|| site.ledger.alive().is_empty());
            }
        });
    });
}

#[test]
fn shutdown_from_a_task() {
    stress("shutdown_from_a_task", |rng| {
        each_runtime(rng, |rng, runtime, site, workers, _| {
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
        each_runtime(rng, |rng, runtime, site, _, _| {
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
                match action {
                    0..=4 => {
                        let (mut expect, job) =
                            Expect::job(site, plan, rng.chance(10), rng.chance(10));
                        let before = address(&job);
                        let refused = if action < 3 {
                            match set.spawn(job) {
                                Ok(key) => {
                                    if rng.chance(20) {
                                        set.abort_handle(key).unwrap().abort();
                                        expect.aborted = true;
                                    }
                                    expected.insert(key, expect);
                                    continue;
                                }
                                Err(error) => rejected_future(error),
                            }
                        } else {
                            match group.spawn(job) {
                                Ok(()) => {
                                    order.push_back(expect);
                                    continue;
                                }
                                Err(error) => rejected_future(error),
                            }
                        };
                        assert_eq!(refused.0, Refused::Full);
                        check_refusal(site, &expect, before, refused.1);
                    }
                    5 | 6 => {
                        let next = block_on(maybe(rng, set.join_next()));
                        if let Some(Some((key, result))) = next {
                            let expect = expected.remove(&key).expect("an unknown key");
                            expect.judge(outcome(result), false);
                        }
                    }
                    _ => {
                        if let Some(Some(result)) = block_on(maybe(rng, group.join_next())) {
                            let expect = order.pop_front().expect("an unknown child");
                            expect.judge(outcome(result), false);
                        }
                    }
                }
                assert_eq!((set.len(), group.len()), (expected.len(), order.len()));
            }
            if rng.chance(50) {
                while let Some((key, result)) = block_on(set.join_next()) {
                    let expect = expected.remove(&key).expect("an unknown key");
                    expect.judge(outcome(result), false);
                }
                assert!(expected.is_empty(), "the set forgot tasks");
                let results = block_on(group.join_all());
                assert_eq!(results.len(), order.len());
                for (expect, result) in order.iter().zip(results) {
                    expect.judge(outcome(result), false);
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
        each_runtime(rng, |rng, runtime, site, workers, capacity| {
            let mut spinners = Vec::new();
            for worker in 0..workers {
                for _ in 1..capacity {
                    let spin = async { pause(usize::MAX).await };
                    spinners.push(spawn(&site.spawner, Place::On(worker), spin).unwrap());
                }
            }
            for _ in 0..rng.range(1, 12) {
                let worker = rng.below(workers);
                let (tx, rx) = ritsu::channel::oneshot::channel();
                let mut timed = None;
                let mut outside = Some(async move { rx.await.is_ok() });
                if rng.chance(50) {
                    outside = None;
                    let time = Duration::from_micros(rng.below(300) as u64);
                    timed = Some(ritsu::time::sleep(time));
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
                block_on(join(task.unwrap())).expect("a task was lost");
                if rng.chance(30) && !spinners.is_empty() {
                    let spinner = spinners.swap_remove(rng.below(spinners.len()));
                    spinner.abort();
                    assert!(matches!(block_on(join(spinner)), Outcome::Cancelled));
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
                                let child = admit(&b, move || async move { value }).await;
                                sum += join(child).await.expect("a child was lost");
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
                total += join(task).await.expect("a parent was lost");
            }
            total / count
        });
        assert_eq!(total, rounds * (rounds - 1) / 2);
        left.shutdown();
        right.shutdown();
    });
}

/// An existing abort handle can still cancel a detached task. This once failed
/// for handles from `compact_abort_handle`.
#[test]
fn compact_abort_handle_survives_detach() {
    for &(name, make) in CONSTRUCTORS {
        let runtime = make(1, 1).unwrap();
        let ledger = Ledger::new();
        let token = ledger.token();
        let mut task = runtime
            .spawn(async move {
                let _token = token;
                std::future::pending::<()>().await;
            })
            .unwrap();
        let right = task.compact_abort_handle();
        task.detach();
        right.abort();
        for _ in 0..2000 {
            if ledger.dropped(0) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let stopped = ledger.dropped(0);
        runtime.shutdown();
        assert!(stopped, "the abort had no effect on Runtime::{name}");
    }
}
