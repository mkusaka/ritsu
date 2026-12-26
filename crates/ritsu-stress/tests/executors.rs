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

#[cfg(target_has_atomic = "64")]
#[test]
fn ticket_executor_model() {
    use ritsu::ticket_executor::TicketExecutor;
    model("ticket_executor_model", 100, |rng, steps| {
        let ledger = Ledger::new();
        let flags = Rc::new(Flags::default());
        let capacity = rng.range(1, 20);
        let mut executor = TicketExecutor::with_capacity(capacity);
        let mut tasks = Vec::new();
        for _ in 0..steps {
            let index = rng.below(tasks.len().max(1));
            match rng.below(10) {
                0..=3 => {
                    let plan = match Plan::random(rng) {
                        Plan::Child => Plan::Yield(1),
                        plan => plan,
                    };
                    let (cargo, answer) = (ledger.token(), ledger.token());
                    let result = answer.id;
                    let flags = flags.clone();
                    let free = executor.available();
                    let spawned = executor.try_spawn_result(async move {
                        let _cargo = &cargo;
                        match plan {
                            Plan::Yield(times) => {
                                for _ in 0..times {
                                    yield_now().await;
                                }
                            }
                            Plan::Flag(index) => flags.wait(index).await,
                            Plan::Panic(times) => {
                                for _ in 0..times {
                                    yield_now().await;
                                }
                                inject();
                            }
                            Plan::Forever | Plan::Child => std::future::pending().await,
                        }
                        answer
                    });
                    note(|| format!("spawn {plan:?} for {result}: {}", spawned.is_ok()));
                    assert_eq!(spawned.is_ok(), free > 0);
                    match spawned {
                        Ok((abort, reply)) => tasks.push((abort, reply, plan, result, false)),
                        Err(future) => {
                            assert!(!ledger.dropped(result), "the refused future is gone");
                            drop(future);
                            assert!(ledger.dropped(result));
                        }
                    }
                }
                4..=6 => {
                    let ran = attempt(|| executor.try_tick());
                    note(|| format!("tick: {ran:?}"));
                }
                7 => {
                    let index = rng.below(FLAGS);
                    note(|| format!("set flag {index}"));
                    flags.set(index);
                }
                8 if !tasks.is_empty() => {
                    note(|| format!("abort {}", tasks[index].3));
                    tasks[index].0.abort();
                    tasks[index].4 = true;
                }
                _ => {}
            }
        }
        (0..FLAGS).for_each(|index| flags.set(index));
        for (abort, _, plan, ..) in &tasks {
            if matches!(plan, Plan::Forever) {
                abort.abort();
            }
        }
        let mut panics = 0;
        while attempt(|| executor.run()).is_none() {
            panics += 1;
            assert!(panics <= tasks.len(), "one panic came out twice");
        }
        assert_eq!(executor.available(), capacity, "slots were lost");
        for (_, reply, plan, result, aborted) in tasks {
            let mut reply = std::pin::pin!(reply);
            let mut context = std::task::Context::from_waker(Waker::noop());
            match std::future::Future::poll(reply.as_mut(), &mut context) {
                Poll::Ready(Ok(value)) => assert_eq!(value.id, result),
                Poll::Ready(Err(_)) => {
                    let may_stop = matches!(plan, Plan::Forever | Plan::Panic(_));
                    assert!(aborted || may_stop, "the result of {plan:?} was lost");
                }
                Poll::Pending => panic!("{plan:?} did not end"),
            }
        }
        drop(executor);
        drop(flags);
        ledger.verify();
    });
}
