//! Several threads with a few operations each.
//!
//! The run ends when no thread can continue. An operation that is still pending
//! then has either to wait or its wake was lost. Counting the threads that can
//! run needs no timeout, because wakes come from these threads only.
//!
//! The bookkeeping uses plain standard locks even in a model. The checker does
//! not see them, so they add neither orders to explore nor synchronization that
//! could hide a missing one.
use crate::{
    derive::message, engine::Engine, subject::judge, Generate, History, Ledger, OpId, Rng, Spec,
    Subject,
};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Arc, Mutex, MutexGuard},
    task::{Context, Poll, Wake, Waker},
};

/// Polls of one operation after which wakes count as endless.
const POLL_LIMIT: usize = 200;

/// How long a waker stands still. No program here needs a tenth of that for the calls of the
/// other clients.
const STAND_STILL: usize = 3_000;

/// When a caller gives up. The count is that of pending polls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Patience {
    Endless,
    // Drop at once, possibly while a wake is on its way.
    Polls(usize),
    // Wait for a wake and drop instead of using it.
    Wakes(usize),
    // Keep it without polling it until the run is over, after the first pending poll or
    // once it is woken. The client has no other call, as a task that is busy.
    Keeps { woken: bool },
}

#[derive(Clone, Debug)]
pub(crate) struct Task<O> {
    worker: usize,
    op: O,
    patience: Patience,
    // Set before a run with weak memory.
    stale: bool,
}

/// With `keep`, some futures are only kept.
pub(crate) fn generate<S: Generate>(
    rng: &mut Rng,
    initial: &S,
    workers: usize,
    tasks: usize,
    mut keep: Option<Rng>,
) -> Vec<Task<S::Op>> {
    assert!(workers <= crate::CLIENTS, "more threads than clients");
    (0..workers * tasks)
        .map(|serial| Task {
            worker: serial % workers,
            stale: false,
            op: initial.op_of(rng, serial as u32, serial % workers),
            patience: match rng.below(8) {
                0 => Patience::Polls(1),
                1 => Patience::Polls(2),
                2 => Patience::Wakes(1),
                3 => Patience::Wakes(2),
                _ => Patience::Endless,
            },
        })
        .map(|mut task| {
            // A client with a last call has to make it, or others block their threads.
            let last = initial.last(task.worker);
            if let (Some(rng), None) = (keep.as_mut(), last) {
                if rng.chance(25) {
                    let woken = rng.chance(50);
                    task.patience = Patience::Keeps { woken };
                }
            }
            task
        })
        .collect()
}

struct Worker<T> {
    current: Option<OpId>,
    woken: bool,
    parked: Option<T>,
    // It does not poll its future any more.
    keeps: bool,
}

struct Board<S: Spec, T> {
    history: History<S::Op, S::Ret>,
    workers: Vec<Worker<T>>,
    // Workers that are neither parked nor finished.
    running: usize,
    // Those of them that stand still in a waker.
    still: usize,
    over: bool,
    // A panic of the real type.
    failure: Option<String>,
}

struct Monitor<S: Spec, E: Engine>(Mutex<Board<S, E::Thread>>, Option<u64>);

impl<S: Spec, E: Engine> Monitor<S, E> {
    // Never hold this over a call into the engine or the subject.
    fn board(&self) -> MutexGuard<'_, Board<S, E::Thread>> {
        self.0.lock().unwrap()
    }

    fn wake(&self, worker: usize, id: OpId) {
        let mut board = self.board();
        // A waker can outlive its operation.
        if board.over || board.workers[worker].current != Some(id) {
            return;
        }
        board.workers[worker].woken = true;
        if board.workers[worker].keeps {
            return;
        }
        let Some(thread) = board.workers[worker].parked.take() else {
            return;
        };
        board.running += 1;
        drop(board);
        E::unpark(thread);
    }

    // Returns whether a wake arrived, as opposed to the end of the run.
    fn wait(&self, worker: usize) -> bool {
        let thread = E::current();
        let mut board = self.board();
        if board.over || board.workers[worker].woken {
            return !board.over;
        }
        board.workers[worker].parked = Some(thread);
        self.rest(board);
        loop {
            let board = self.board();
            if board.over || board.workers[worker].woken {
                return board.workers[worker].woken;
            }
            drop(board);
            E::park();
        }
    }

    // Stay with a future that is only kept until the run is over, because its end would
    // wake others.
    fn keep(&self, worker: usize) {
        let thread = E::current();
        let mut board = self.board();
        if board.over {
            return;
        }
        board.workers[worker].keeps = true;
        board.workers[worker].parked = Some(thread);
        self.rest(board);
        while !self.board().over {
            E::park();
        }
    }

    // One worker less can run. The last one ends the run.
    fn rest(&self, mut board: MutexGuard<'_, Board<S, E::Thread>>) {
        board.running -= 1;
        if board.running == 0 {
            self.end(board);
        }
    }

    fn end(&self, mut board: MutexGuard<'_, Board<S, E::Thread>>) {
        board.over = true;
        let Board {
            history, workers, ..
        } = &mut *board;
        let mut parked = Vec::new();
        for worker in workers {
            if let Some(thread) = worker.parked.take() {
                let id = worker.current.expect("only pending operations park");
                if worker.keeps && worker.woken {
                    history.kept(id);
                } else {
                    history.stuck(id);
                }
                parked.push(thread);
            }
        }
        drop(board);
        parked.into_iter().for_each(E::unpark);
    }

    // A waker is code of the user and can block, both when it is called and when its last clone
    // goes. So stand still until all others have finished or wait. If one of them cannot
    // get there, it waits for something that this thread holds, such as a lock.
    fn stand_still(&self, id: OpId) {
        let some = |choice: u64| Rng::new(choice ^ id.0 as u64).chance(50);
        if !self.1.is_some_and(some) || std::thread::panicking() {
            return;
        }
        self.board().still += 1;
        for _ in 0..STAND_STILL {
            let board = self.board();
            // Each that stands still can go on once the others have.
            if board.over || board.running == board.still {
                break;
            }
            drop(board);
            E::pause();
        }
        let mut board = self.board();
        if !board.over && board.running != board.still {
            board.failure.get_or_insert(String::from(
                "while a waker blocks, another call that need not wait does not return",
            ));
        }
        board.still -= 1;
    }

    // Returns false when the run is over.
    fn perform<A: Subject<S>>(self: &Arc<Self>, subject: &A, task: &Task<S::Op>) -> bool {
        let worker = task.worker;
        let mut call = subject.start(&task.op);
        let (id, mut start) = {
            let mut board = self.board();
            if board.over {
                // Only after a failure of another worker.
                std::mem::forget(call);
                return false;
            }
            let id = board.history.begin(task.op.clone());
            let previous = board.workers[worker].current.replace(id);
            board.workers[worker].woken = false;
            let start = board.history.start(id);
            if task.stale {
                board.history.stale(id, previous);
            }
            (id, start)
        };
        let bell = || {
            Waker::from(Arc::new(Bell {
                monitor: self.clone(),
                worker,
                id,
            }))
        };
        // Usually the same one for each poll. If wakers stand still, each poll has its own and only the
        // call keeps a clone, so that its last one goes in there and not here.
        let mut kept = self.1.is_none().then(bell);
        let mut woken = false;
        for count in 1..=POLL_LIMIT {
            let own = kept.take().unwrap_or_else(bell);
            let polled = catch_unwind(AssertUnwindSafe(|| {
                call.as_mut().poll(&mut Context::from_waker(&own))
            }));
            if self.1.is_none() {
                kept = Some(own);
            } else {
                drop(own);
            }
            match polled {
                Ok(Poll::Pending) => {}
                Ok(Poll::Ready(ret)) => {
                    let mut board = self.board();
                    board.history.ready(id, start, ret);
                    return true;
                }
                Err(panic) => {
                    // A lock is probably poisoned, and then a destructor would
                    // panic as well.
                    std::mem::forget(call);
                    self.fail(message(&*panic));
                    return false;
                }
            }
            self.board().history.pending(id, start, woken);
            if let Patience::Keeps { woken } = task.patience {
                if !woken || self.wait(worker) {
                    self.keep(worker);
                }
                if self.board().failure.is_some() {
                    std::mem::forget(call);
                }
                return false;
            }
            if task.patience != Patience::Polls(count) {
                if !self.wait(worker) {
                    if self.board().failure.is_some() {
                        std::mem::forget(call);
                    }
                    return false;
                }
                if task.patience != Patience::Wakes(count) {
                    let mut board = self.board();
                    woken = std::mem::take(&mut board.workers[worker].woken);
                    start = board.history.now();
                    continue;
                }
            }
            let start = self.board().history.now();
            drop(call);
            let mut board = self.board();
            board.history.dropped(id, start);
            return true;
        }
        self.fail(format!(
            "{:?} was woken {POLL_LIMIT} times for nothing",
            task.op
        ));
        false
    }

    fn fail(&self, reason: String) {
        let mut board = self.board();
        board.failure.get_or_insert(reason);
        board.running -= 1;
        self.end(board);
    }
}

struct Bell<S: Spec, E: Engine> {
    monitor: Arc<Monitor<S, E>>,
    worker: usize,
    id: OpId,
}
impl<S: Spec, E: Engine> Wake for Bell<S, E> {
    fn wake(self: Arc<Self>) {
        self.monitor.wake(self.worker, self.id);
        self.monitor.stand_still(self.id);
    }
}
impl<S: Spec, E: Engine> Drop for Bell<S, E> {
    fn drop(&mut self) {
        self.monitor.stand_still(self.id);
    }
}

/// With `still`, some wakers stand still.
pub(crate) fn run<S, A, E>(
    initial: &S,
    tasks: &[Task<S::Op>],
    still: Option<u64>,
) -> Result<(), String>
where
    S: Generate,
    A: Subject<S>,
    E: Engine,
{
    let ledger = Ledger::default();
    let subject = Arc::new(A::new(initial, &ledger));
    let count = tasks.iter().map(|task| task.worker + 1).max().unwrap_or(0);
    let count = count.max(initial.clients());
    let board = Mutex::new(Board {
        history: History::default(),
        workers: (0..count)
            .map(|_| Worker {
                current: None,
                woken: false,
                parked: None,
                keeps: false,
            })
            .collect(),
        running: count,
        still: 0,
        over: false,
        failure: None,
    });
    let monitor = Arc::new(Monitor::<S, E>(board, still));
    let mut handles = Vec::new();
    for worker in 0..count {
        let mut own: Vec<_> = tasks
            .iter()
            .filter(|t| t.worker == worker)
            .cloned()
            .collect();
        own.extend(initial.last(worker).map(|op| Task {
            worker,
            op,
            patience: Patience::Endless,
            stale: false,
        }));
        for task in &mut own {
            task.stale = E::WEAK && initial.may_be_stale(&task.op);
        }
        let (monitor, subject) = (monitor.clone(), subject.clone());
        handles.push(E::spawn(Box::new(move || {
            let finished = own.iter().all(|task| {
                // Starting or dropping a call can panic as well.
                let result = catch_unwind(AssertUnwindSafe(|| monitor.perform(&*subject, task)));
                result.unwrap_or_else(|panic| {
                    monitor.fail(message(&*panic));
                    false
                })
            });
            if finished {
                monitor.rest(monitor.board());
            }
        })));
    }
    handles.into_iter().for_each(E::join);
    let failure = monitor.board().failure.take();
    if let Some(reason) = failure {
        std::mem::forget(subject);
        return Err(format!("{reason}\n{}", monitor.board().history));
    }
    drop(subject);
    let board = monitor.board();
    judge(initial, &board.history, &ledger)
}
