//! Random orders in which now and then one thread is held up for long.
//!
//! In a random order a thread rarely waits for more than a few steps of the others. So a
//! window between two of its operations stays short, and a fault that needs another thread to
//! sleep, wake and sleep again inside of it is not found. A system does hold up threads like
//! this, when it gives their processor to others.
use crate::Rng;
use shuttle::scheduler::{RandomScheduler, Schedule, Scheduler, Task, TaskId};

/// One of so many steps begins to hold up the thread that made it.
const RARITY: usize = 20;
/// The most steps of others meanwhile. Shorter ones are as likely as longer ones.
const LONGEST: usize = 1000;

pub(crate) struct Stalls {
    order: RandomScheduler,
    rng: Rng,
    held: Option<(TaskId, usize)>,
}

impl Stalls {
    pub(crate) fn new(seed: u64, orders: usize) -> Self {
        Self {
            order: RandomScheduler::new_from_seed(seed, orders),
            rng: Rng::new(seed),
            held: None,
        }
    }
}

impl Scheduler for Stalls {
    fn new_execution(&mut self) -> Option<Schedule> {
        self.held = None;
        self.order.new_execution()
    }

    fn next_task(
        &mut self,
        runnable: &[&Task],
        current: Option<TaskId>,
        is_yielding: bool,
    ) -> Option<TaskId> {
        self.held = self
            .held
            .and_then(|(task, left)| Some((task, left.checked_sub(1)?)));
        if self.held.is_none() && self.rng.below(RARITY) == 0 {
            self.held = current.map(|task| (task, self.rng.below(LONGEST)));
        }
        let others: Vec<&Task> = runnable
            .iter()
            .copied()
            .filter(|task| self.held.is_none_or(|(held, _)| held != task.id()))
            .collect();
        // Nobody else can go on, so waiting longer would change nothing.
        let runnable = if others.is_empty() { runnable } else { &others };
        self.order.next_task(runnable, current, is_yielding)
    }

    fn next_u64(&mut self) -> u64 {
        self.order.next_u64()
    }
}
