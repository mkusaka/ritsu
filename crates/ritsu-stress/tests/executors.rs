//! The single-threaded executors under random spawns, wakes, aborts and
//! panics. A seed reproduces these cases exactly.

use ritsu::{coop::yield_now, Task};
use ritsu_stress::adapter::local_executor;
use ritsu_stress::harness::{inject, Injected};
use ritsu_stress::{model, note, Ledger, Rng, Token};
use std::{
    cell::{Cell, RefCell},
    future::poll_fn,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    task::{Poll, Waker},
};

#[derive(Clone, Copy, Debug)]
enum Plan {
    Yield(usize),
    Forever,
    Panic(usize),
    /// Wait for a flag that a later step sets.
    Flag(usize),
    /// Spawn a child on the same executor and await it.
    Child,
}
impl Plan {
    fn random(rng: &mut Rng) -> Self {
        match rng.below(8) {
            0..=2 => Self::Yield(rng.below(5)),
            3 => Self::Forever,
            4 => Self::Panic(rng.below(3)),
            5 | 6 => Self::Flag(rng.below(FLAGS)),
            _ => Self::Child,
        }
    }
}

const FLAGS: usize = 4;
#[derive(Default)]
struct Flags([(Cell<bool>, RefCell<Vec<Waker>>); FLAGS]);
impl Flags {
    async fn wait(&self, index: usize) {
        let (set, wakers) = &self.0[index];
        poll_fn(|cx| {
            if set.get() {
                return Poll::Ready(());
            }
            wakers.borrow_mut().push(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
    /// Wakers of finished tasks and duplicates are woken too.
    fn set(&self, index: usize) {
        self.0[index].0.set(true);
        self.0[index].1.borrow().iter().for_each(Waker::wake_by_ref);
    }
}

/// Run executor code and report whether an injected panic came out.
fn attempt<T>(work: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(value) => Some(value),
        Err(payload) if payload.is::<Injected>() => None,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

struct Entry {
    task: Task<Token>,
    plan: Plan,
    result: usize,
    aborted: bool,
}

#[test]
fn local_executor_model() {
    model("local_executor_model", 80, |rng, steps| {
        let ledger = Ledger::new();
        let flags = Rc::new(Flags::default());
        let executor = Rc::new(local_executor());
        let mut tasks: Vec<Entry> = Vec::new();
        for _ in 0..steps {
            let index = rng.below(tasks.len().max(1));
            match rng.below(12) {
                0..=3 => {
                    let plan = Plan::random(rng);
                    let (cargo, answer) = (ledger.token(), ledger.token());
                    let result = answer.id;
                    note(|| format!("spawn {plan:?} for {result}"));
                    let (flags, ledger) = (flags.clone(), ledger.clone());
                    let inner = Rc::downgrade(&executor);
                    let task = executor.spawn_local(async move {
                        let _cargo = &cargo;
                        match plan {
                            Plan::Yield(times) => {
                                for _ in 0..times {
                                    yield_now().await;
                                }
                            }
                            Plan::Forever => std::future::pending().await,
                            Plan::Panic(times) => {
                                for _ in 0..times {
                                    yield_now().await;
                                }
                                inject();
                            }
                            Plan::Flag(index) => flags.wait(index).await,
                            Plan::Child => {
                                let value = ledger.token();
                                let id = value.id;
                                let child = inner.upgrade().unwrap().spawn_local(async move {
                                    yield_now().await;
                                    value
                                });
                                assert_eq!(child.await.unwrap().id, id);
                            }
                        }
                        answer
                    });
                    tasks.push(Entry {
                        task,
                        plan,
                        result,
                        aborted: false,
                    });
                }
                4..=6 => {
                    let ran = attempt(|| executor.tick());
                    note(|| format!("tick: {ran:?}"));
                }
                7 => {
                    let index = rng.below(FLAGS);
                    note(|| format!("set flag {index}"));
                    flags.set(index);
                }
                8 if !tasks.is_empty() => {
                    note(|| format!("abort {}", tasks[index].result));
                    tasks[index].task.abort();
                    tasks[index].aborted = true;
                }
                9 if !tasks.is_empty() => {
                    let entry = tasks.swap_remove(index);
                    let detach = rng.chance(50);
                    note(|| format!("release {}, detach {detach}", entry.result));
                    if detach {
                        entry.task.detach();
                    }
                }
                10 if !tasks.is_empty() => {
                    let mut entry = tasks.swap_remove(index);
                    note(|| format!("join {}", entry.result));
                    match entry.plan {
                        Plan::Flag(index) => flags.set(index),
                        Plan::Forever => {
                            entry.task.abort();
                            entry.aborted = true;
                        }
                        _ => {}
                    }
                    let panics = matches!(entry.plan, Plan::Panic(_));
                    let result = loop {
                        // Panics of other tasks come out here as well.
                        if let Some(result) = attempt(|| executor.run_until(&mut entry.task)) {
                            break result;
                        }
                    };
                    match result {
                        Ok(value) => {
                            assert_eq!(value.id, entry.result, "another result");
                            assert!(!panics);
                        }
                        Err(_) => assert!(entry.aborted || panics, "a result was lost"),
                    }
                }
                _ => {}
            }
        }
        // Everything that can finish must do so without further wakes.
        (0..FLAGS).for_each(|index| flags.set(index));
        while attempt(|| executor.tick()) != Some(false) {}
        for entry in &mut tasks {
            if matches!(entry.plan, Plan::Forever) {
                continue;
            }
            let done = attempt(|| {
                executor.run_until(poll_fn(|cx| {
                    let task = std::pin::Pin::new(&mut entry.task);
                    Poll::Ready(std::future::Future::poll(task, cx))
                }))
            });
            let done = done.expect("the queue was empty");
            assert!(
                done.is_ready(),
                "{:?} sleeps in an idle executor",
                entry.plan
            );
        }
        let _ = attempt(|| drop(executor));
        drop(tasks);
        drop(flags);
        ledger.verify();
    });
}
