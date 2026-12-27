//! Execute generated schedules and check ownership after every step.
//! Earlier tasks retain their wakers across same-index installations.

use proptest::prelude::*;
use ritsu::{Cancelled, LocalExecutor, Task};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::{poll_fn, Future},
    pin::Pin,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
    time::Duration,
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
    Join(bool),
    Detach,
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
        3 => any::<bool>().prop_map(Step::Join),
        1 => Just(Step::Detach),
        1 => Just(Step::Abort),
        1 => Just(Step::Drop),
    ]
}

#[derive(Default)]
struct Notice(AtomicUsize);

impl Wake for Notice {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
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

    fn observe(&self, observer: &Waker) -> Option<Poll<Result<usize, Cancelled>>> {
        let mut handle = self.task.borrow_mut();
        let job = handle.as_mut()?;
        let mut cx = Context::from_waker(observer);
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
    let observers = [Arc::new(Notice::default()), Arc::new(Notice::default())];
    let mut registered = None;
    let mut notified = None;
    // Force a final disposition even when the last step left the task asleep.
    let drain = Turn {
        ready: true,
        wake: false,
        before: false,
        control: Control::Keep,
    };
    // Detached jobs have no abort handle. Drive one final Ready instead.
    let close = [
        Step::Abort,
        Step::Wake,
        Step::Tick(drain),
        Step::Join(false),
        Step::Join(true),
    ];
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
            Step::Detach => {
                if let Some(task) = actual.task.take() {
                    task.detach();
                }
                handle = false;
            }
            Step::Tick(turn) => {
                actual.turn.set(Some(turn));
                assert_eq!(owner.tick(), matches!(phase, Runnable | Cleanup));
                if phase == Cleanup {
                    phase = Aborted;
                } else if phase == Runnable {
                    polls += 1;
                    let cancelling = handle && turn.control != Control::Keep;
                    handle &= turn.control != Control::Drop;
                    phase = if turn.ready {
                        Value
                    } else if cancelling {
                        Aborted
                    } else if turn.wake {
                        Runnable
                    } else {
                        Sleeping
                    };
                }
            }
            Step::Join(which) => {
                let id = usize::from(which);
                let observer = Waker::from(observers[id].clone());
                let expected = match phase {
                    Value => Poll::Ready(Ok(serial)),
                    Aborted => Poll::Ready(Err(Cancelled)),
                    _ => Poll::Pending,
                };
                assert_eq!(actual.observe(&observer), handle.then_some(expected));
                if handle && !phase.done() {
                    registered = Some(id);
                }
                handle &= !phase.done();
            }
        }
        if !handle {
            registered = None;
        }
        if phase.done() {
            notified = notified.or(registered.take());
        }
        for (id, observer) in observers.iter().enumerate() {
            let wakes = observer.0.load(Ordering::Relaxed);
            assert_eq!(wakes, usize::from(notified == Some(id)));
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

#[derive(Clone, Debug)]
enum Action {
    Wake(usize),
    Abort(usize),
    Stale,
    Tick(bool),
}

const WORKING_SET: usize = 4;

fn action() -> impl Strategy<Value = Action> {
    prop_oneof![
        3 => (0..WORKING_SET).prop_map(Action::Wake),
        2 => (0..WORKING_SET).prop_map(Action::Abort),
        1 => Just(Action::Stale),
        4 => any::<bool>().prop_map(Action::Tick),
    ]
}

fn resident(owner: &LocalExecutor, id: usize) -> Rc<Actual> {
    let task = Rc::new(Actual::default());
    task.spawn(owner, id);
    task
}

fn check_fifo(actions: Vec<Action>) {
    let owner = LocalExecutor::new();
    let mut jobs: Vec<_> = (0..WORKING_SET).map(|id| resident(&owner, id)).collect();
    let mut ready: VecDeque<_> = (0..WORKING_SET).collect();
    let mut aborted = [false; WORKING_SET];
    let mut stale = Vec::<Waker>::new();
    for action in actions {
        match action {
            Action::Wake(id) => {
                if let Some(waker) = jobs[id].waker.borrow().as_ref() {
                    waker.wake_by_ref();
                }
                if !ready.contains(&id) {
                    ready.push_back(id);
                }
            }
            Action::Abort(id) => {
                jobs[id].control(Control::Abort);
                aborted[id] = true;
                if !ready.contains(&id) {
                    ready.push_back(id);
                }
            }
            Action::Stale => {
                for old in &stale {
                    old.wake_by_ref();
                }
            }
            Action::Tick(wake) => {
                let Some(id) = ready.pop_front() else {
                    assert!(!owner.tick());
                    continue;
                };
                let job = &jobs[id];
                let before = job.polls.get();
                job.turn.set(Some(Turn {
                    ready: false,
                    wake,
                    before: false,
                    control: Control::Keep,
                }));
                assert!(owner.tick());
                if aborted[id] {
                    assert_eq!(job.polls.get(), before);
                    assert_eq!(job.bodies.get(), 1);
                    let seen = job.observe(Waker::noop());
                    assert_eq!(seen, Some(Poll::Ready(Err(Cancelled))));
                    stale.extend(job.waker.take());
                    jobs[id] = resident(&owner, id);
                    aborted[id] = false;
                    ready.push_back(id);
                } else {
                    assert_eq!(job.polls.get(), before + 1);
                    assert_eq!(job.bodies.get(), 0);
                    if wake {
                        ready.push_back(id);
                    }
                }
            }
        }
    }

    // Every pending resident now owes exactly one cancellation turn,
    // regardless of previous wakes and aborts.
    for job in &jobs {
        job.control(Control::Abort);
    }
    for _ in 0..WORKING_SET {
        assert!(owner.tick());
    }
    assert!(!owner.tick());
    for job in jobs {
        assert_eq!(job.bodies.get(), 1);
        assert_eq!(
            job.observe(Waker::noop()),
            Some(Poll::Ready(Err(Cancelled)))
        );
    }
}

// Nested ticks leave several distinct poll leases live at once.
// Each wake during a poll goes behind every nested arrival even when
// the wake happened before the nested task was spawned.
struct Stack {
    owner: std::rc::Weak<LocalExecutor>,
    schedule: Vec<(Control, bool)>,
    tasks: RefCell<Vec<Option<Task<usize>>>>,
    returned: RefCell<Vec<usize>>,
    drops: Rc<Cell<usize>>,
}

impl Stack {
    fn enter(self: &Rc<Self>, level: usize) {
        let stack = self.clone();
        let owner = self.owner.upgrade().unwrap();
        let body = Count(self.drops.clone());
        let mut first = true;
        let job = owner.spawn_local(poll_fn(move |cx| {
            let _live = &body;
            if !std::mem::take(&mut first) {
                stack.returned.borrow_mut().push(level);
                return Poll::Ready(level);
            }
            let (control, early) = stack.schedule[level];
            if early {
                cx.waker().wake_by_ref();
            }
            if level + 1 < stack.schedule.len() {
                stack.enter(level + 1);
            }
            let mut tasks = stack.tasks.borrow_mut();
            match control {
                Control::Keep => {}
                Control::Abort => tasks[level].as_ref().unwrap().abort(),
                Control::Drop => drop(tasks[level].take()),
            }
            if !early {
                cx.waker().wake_by_ref();
            }
            Poll::Pending
        }));
        self.tasks.borrow_mut().push(Some(job));
        assert!(owner.tick());
    }
}

fn nested_ticks(schedule: Vec<(Control, bool)>) {
    let owner = Rc::new(LocalExecutor::new());
    let stack = Rc::new(Stack {
        owner: Rc::downgrade(&owner),
        schedule,
        tasks: RefCell::new(Vec::new()),
        returned: RefCell::new(Vec::new()),
        drops: Rc::new(Cell::new(0)),
    });
    stack.enter(0);
    for (level, &(control, _)) in stack.schedule.iter().enumerate().rev() {
        if control == Control::Keep {
            assert!(owner.tick());
            assert_eq!(stack.returned.borrow_mut().pop(), Some(level));
        }
    }
    assert!(!owner.tick());
    assert_eq!(stack.drops.get(), stack.schedule.len());
    let tasks = stack.tasks.take();
    assert_eq!(tasks.len(), stack.schedule.len());
    for (level, job) in tasks.into_iter().enumerate() {
        match stack.schedule[level].0 {
            Control::Keep => assert_eq!(owner.run_until(job.unwrap()), Ok(level)),
            Control::Abort => assert_eq!(owner.run_until(job.unwrap()), Err(Cancelled)),
            Control::Drop => assert!(job.is_none()),
        }
    }
}

fn nesting() -> impl Strategy<Value = Vec<(Control, bool)>> {
    let control = prop_oneof![
        3 => Just(Control::Keep),
        1 => Just(Control::Abort),
        1 => Just(Control::Drop),
    ];
    prop::collection::vec((control, any::<bool>()), 1..10)
}

struct WorkerReceipt {
    polls: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
    first: Option<std::sync::mpsc::Sender<Waker>>,
}

impl Future for WorkerReceipt {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.polls.fetch_add(1, Ordering::Relaxed);
        if let Some(sender) = self.first.take() {
            sender.send(cx.waker().clone()).unwrap();
        }
        Poll::Pending
    }
}

impl Drop for WorkerReceipt {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::Relaxed);
    }
}

fn close_workers(workers: usize, actions: Vec<(Control, bool)>) {
    let runtime = ritsu::Runtime::with_work_stealing(workers, actions.len()).unwrap();
    let spawner = runtime.spawner();
    let mut live = Vec::new();
    let mut joins = Vec::new();
    let mut held = Vec::new();
    for (control, wake) in actions {
        let polls = Arc::new(AtomicUsize::new(0));
        let drops = Arc::new(AtomicUsize::new(0));
        let (first, wait) = std::sync::mpsc::channel();
        let task = runtime
            .spawn(WorkerReceipt {
                polls: polls.clone(),
                drops: drops.clone(),
                first: Some(first),
            })
            .unwrap();
        live.push((wait, task, polls, drops, control, wake));
    }
    for (wait, task, polls, drops, control, wake) in live {
        let signal = wait.recv_timeout(Duration::from_secs(60)).unwrap();
        let abort = task.abort_handle();
        if wake {
            signal.wake_by_ref();
        }
        match control {
            Control::Keep => joins.push(task),
            Control::Abort => {
                abort.abort();
                joins.push(task);
            }
            Control::Drop => task.detach(),
        }
        held.push((signal, abort, polls, drops));
    }
    drop(runtime);
    assert_eq!(spawner.outstanding_tasks(), 0);
    let owner = LocalExecutor::new();
    for task in joins {
        assert!(owner.run_until(task).unwrap_err().is_cancelled());
    }
    for (signal, abort, polls, drops) in held {
        let before = polls.load(Ordering::Relaxed);
        assert!(before > 0);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        abort.abort();
        signal.wake();
        assert_eq!(polls.load(Ordering::Relaxed), before);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }
    assert_eq!(spawner.outstanding_tasks(), 0);
}

proptest! {
    #[test]
    fn worker_shutdown_reclaims_bodies_with_escaped_signals(
        workers in 1..4usize, schedule in nesting()
    ) {
        close_workers(workers, schedule);
    }

    #[test]
    fn nested_polls_preserve_outer_leases(schedule in nesting()) {
        nested_ticks(schedule);
    }

    #[test]
    fn fifo_service_survives_repeated_slot_reuse(
        actions in prop::collection::vec(action(), 0..96)
    ) {
        check_fifo(actions);
    }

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
