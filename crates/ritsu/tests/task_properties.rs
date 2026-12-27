//! Execute generated schedules and check ownership after every step.
//! Earlier tasks retain their wakers across same-index installations.

use proptest::prelude::*;
use ritsu::{Cancelled, LocalExecutor, Task};
use std::{
    cell::{Cell, RefCell},
    future::{poll_fn, Future},
    pin::Pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Keep,
    Abort,
    Drop,
}

#[derive(Clone, Copy, Debug)]
struct Turn {
    ready: bool,
    wake: bool,
    before: bool,
    control: Control,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Wake,
    Stale,
    Tick(Turn),
    Abort,
    Drop,
    Join,
}

fn step() -> impl Strategy<Value = Step> {
    let control = prop_oneof![
        6 => Just(Control::Keep),
        1 => Just(Control::Abort),
        1 => Just(Control::Drop),
    ];
    let turn = (0..4u8, any::<bool>(), any::<bool>(), control);
    prop_oneof![
        5 => turn.prop_map(|(n, wake, before, control)| Step::Tick(Turn {
            ready: n == 0,
            wake,
            before,
            control,
        })),
        3 => Just(Step::Wake),
        2 => Just(Step::Stale),
        2 => Just(Step::Join),
        1 => Just(Step::Abort),
        1 => Just(Step::Drop),
    ]
}

struct Count(Rc<Cell<usize>>);

impl Drop for Count {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct Output {
    serial: usize,
    _guard: Count,
}

#[derive(Default)]
struct Actual {
    task: RefCell<Option<Task<Output>>>,
    turn: Cell<Option<Turn>>,
    waker: RefCell<Option<Waker>>,
    polls: Cell<usize>,
    produced: Cell<usize>,
    bodies: Rc<Cell<usize>>,
    outputs: Rc<Cell<usize>>,
}

impl Actual {
    fn control(&self, action: Control) {
        match action {
            Control::Keep => {}
            Control::Abort => {
                if let Some(job) = self.task.borrow().as_ref() {
                    job.abort();
                }
            }
            Control::Drop => drop(self.task.take()),
        }
    }

    fn spawn(self: &Rc<Self>, owner: &LocalExecutor, serial: usize) {
        let task = self.clone();
        let body = Count(self.bodies.clone());
        let future = poll_fn(move |cx| {
            let _live = &body;
            task.polls.set(task.polls.get() + 1);
            task.waker.replace(Some(cx.waker().clone()));
            let turn = task.turn.take().unwrap();
            if turn.before {
                task.control(turn.control);
            }
            if turn.wake {
                cx.waker().wake_by_ref();
            }
            if !turn.before {
                task.control(turn.control);
            }
            if turn.ready {
                task.produced.set(task.produced.get() + 1);
                Poll::Ready(Output {
                    serial,
                    _guard: Count(task.outputs.clone()),
                })
            } else {
                Poll::Pending
            }
        });
        self.task.replace(Some(owner.spawn_local(future)));
    }

    fn observe(&self) -> Option<Poll<Result<usize, Cancelled>>> {
        let mut handle = self.task.borrow_mut();
        let job = handle.as_mut()?;
        let mut cx = Context::from_waker(Waker::noop());
        let seen = Pin::new(job).poll(&mut cx);
        if seen.is_ready() {
            handle.take();
        }
        Some(seen.map(|result| result.map(|output| output.serial)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Runnable,
    Sleeping,
    Cleanup,
    Value,
    Aborted,
}

impl Phase {
    fn done(self) -> bool {
        matches!(self, Self::Value | Self::Aborted)
    }
}

fn round(owner: &LocalExecutor, serial: usize, steps: Vec<Step>, stale: &mut Vec<Waker>) {
    use Phase::*;
    let actual = Rc::new(Actual::default());
    actual.spawn(owner, serial);
    let mut phase = Runnable;
    let mut handle = true;
    let mut polls = 0;
    // Force a final disposition even when the last step left the task asleep.
    let drain = Turn {
        ready: false,
        wake: false,
        before: false,
        control: Control::Keep,
    };
    let close = [Step::Abort, Step::Tick(drain), Step::Join, Step::Join];
    for step in steps.into_iter().chain(close) {
        match step {
            Step::Stale => {
                for old in stale.iter() {
                    old.wake_by_ref();
                }
            }
            Step::Wake => {
                if let Some(waker) = actual.waker.borrow().as_ref() {
                    waker.wake_by_ref();
                }
                if phase == Sleeping {
                    phase = Runnable;
                }
            }
            Step::Abort | Step::Drop => {
                let withdraw = matches!(step, Step::Drop);
                let action = if withdraw {
                    Control::Drop
                } else {
                    Control::Abort
                };
                actual.control(action);
                if handle && !phase.done() {
                    phase = Cleanup;
                }
                handle &= !withdraw;
            }
            Step::Tick(turn) => {
                actual.turn.set(Some(turn));
                assert_eq!(owner.tick(), matches!(phase, Runnable | Cleanup));
                if phase == Cleanup {
                    phase = Aborted;
                } else if phase == Runnable {
                    polls += 1;
                    handle &= turn.control != Control::Drop;
                    phase = if turn.ready {
                        Value
                    } else if turn.control != Control::Keep {
                        Aborted
                    } else if turn.wake {
                        Runnable
                    } else {
                        Sleeping
                    };
                }
            }
            Step::Join => {
                let expected = match phase {
                    Value => Poll::Ready(Ok(serial)),
                    Aborted => Poll::Ready(Err(Cancelled)),
                    _ => Poll::Pending,
                };
                assert_eq!(actual.observe(), handle.then_some(expected));
                handle &= !phase.done();
            }
        }
        assert_eq!(actual.task.borrow().is_some(), handle);
        assert_eq!(actual.polls.get(), polls);
        assert_eq!(actual.bodies.get(), usize::from(phase.done()));
        assert_eq!(actual.produced.get(), usize::from(phase == Value));
        assert_eq!(actual.outputs.get(), usize::from(phase == Value && !handle));
    }
    assert!(phase.done() && !handle);
    assert!(!owner.tick());
    stale.extend(actual.waker.take());
}

proptest! {
    #[test]
    fn wake_poll_abort_and_drop_keep_a_single_owner(
        rounds in prop::collection::vec(prop::collection::vec(step(), 0..32), 1..5)
    ) {
        let owner = LocalExecutor::new();
        let mut stale = Vec::new();
        for (serial, steps) in rounds.into_iter().enumerate() {
            round(&owner, serial, steps, &mut stale);
        }

        let next = owner.spawn_local(std::future::pending::<()>());
        assert!(owner.tick());
        for old in stale {
            old.wake();
        }
        assert!(!owner.tick());
        next.abort();
        assert_eq!(owner.run_until(next), Err(Cancelled));
    }
}
