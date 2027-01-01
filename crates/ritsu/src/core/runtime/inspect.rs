//! What a runtime holds and what its workers do. For tests that look for leaks, and for a program
//! that got stuck. Nothing here costs anything until it is called.
#[cfg(not(ritsu_core_model))]
use super::Shared;
use super::Spawner;
#[cfg(not(ritsu_core_model))]
use crate::moving_core::sys::sync::{atomic::Ordering::SeqCst, TryLockError};
#[cfg(not(ritsu_core_model))]
use std::{
    collections::BTreeMap,
    fmt::Write,
    time::{Duration, Instant},
};

/// Counts at one moment. Each part is read on its own, so under load they do not fit together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    /// Tasks whose future still exists, without those of `spawn_local`.
    pub tasks: usize,
    /// Places that are taken, if the runtime has a limit.
    pub places: usize,
    /// Sockets, pipes and other sources that the driver watches.
    pub sources: usize,
    /// Timers that have not fired.
    pub timers: usize,
}

impl Spawner {
    /// Unstable queue and admission sample. A cancelled call leaves the line on drop.
    /// The warning can miss wrapped wakers and cannot rule out alternate progress.
    #[cfg(feature = "counters")]
    pub fn metrics(&self) -> crate::moving_core::metrics::Sample {
        use std::sync::atomic::Ordering::Relaxed;
        let shared = self.shared();
        let mut sample = crate::moving_core::metrics::Sample::queues(
            shared
                .workers
                .iter()
                .map(|worker| worker.queued.load(Relaxed) + worker.pinned.load(Relaxed)),
        );
        if let Some(room) = &shared.seats {
            let (most, callers) = room.sample(&mut sample);
            if most > 0 && callers.len() >= most {
                let holders = shared.workers.iter().map(|worker| {
                    worker
                        .queue
                        .lock()
                        .unwrap()
                        .roll
                        .iter()
                        .filter(|task| {
                            let (header, id) = task.identity();
                            header.seated && callers.contains(&id) && !task.retired()
                        })
                        .count()
                });
                sample.all_waiting = holders.sum::<usize>() == most;
            }
        }
        sample
    }

    /// Count what the runtime holds. This visits every worker and takes a lock at each.
    pub fn inventory(&self) -> Inventory {
        let shared = self.shared();
        // A worker can defer removal until its next queue visit.
        let live = |worker: &super::Worker| {
            worker
                .lock()
                .queue
                .roll
                .iter()
                .filter(|t| !t.retired())
                .count()
        };
        Inventory {
            tasks: shared.workers.iter().map(live).sum(),
            places: shared.seats.as_ref().map_or(0, |seats| seats.used()),
            sources: shared
                .event_drivers()
                .map(crate::moving_core::driver::Driver::count_sources)
                .sum(),
            timers: shared
                .event_drivers()
                .map(crate::moving_core::driver::Driver::count_timers)
                .sum(),
        }
    }

    /// Say in words what the workers do, which tasks exist and what they can wait for.
    ///
    /// For somebody who looks for the reason of a hang. It looks twice, a moment apart, because a
    /// worker whose turn does not change is stuck in one. A lock that stays taken is named and not
    /// waited for.
    ///
    /// **It is not one moment.** Each value is read on its own while the workers go on, so two of them can
    /// contradict each other without a fault. In a real hang nothing changes any more.
    ///
    /// The words of the scheduler and the names of futures need the feature `diagnostics`.
    #[cfg(not(ritsu_core_model))]
    pub fn report(&self) -> String {
        let shared = self.shared();
        let mut text = String::new();
        let before = turns(shared);
        std::thread::sleep(Duration::from_millis(50));
        #[cfg(feature = "diagnostics")]
        let _ = writeln!(text, "scheduler: {}", shared.driver.duty.describe());
        let mut kinds = BTreeMap::<&str, [usize; 2]>::new();
        for (number, worker) in shared.workers.iter().enumerate() {
            let turn = worker.turns.load(SeqCst);
            let moves = if turn == before[number] {
                "same turn"
            } else {
                "goes on"
            };
            let _ = write!(text, "worker {number}: {moves} ({turn})");
            #[cfg(feature = "diagnostics")]
            {
                let seat = shared.driver.duty.describe_seat(number);
                let _ = write!(text, ", {seat}");
                if let Some(name) = shared.probe.name(number) {
                    let _ = write!(text, ", in {name:?}");
                }
            }
            let end = Instant::now() + Duration::from_secs(1);
            let queue = loop {
                match worker.queue.try_lock() {
                    Ok(queue) => break Some(queue),
                    Err(TryLockError::Poisoned(_)) => break None,
                    Err(TryLockError::WouldBlock) if Instant::now() > end => break None,
                    Err(TryLockError::WouldBlock) => std::thread::yield_now(),
                }
            };
            let Some(queue) = queue else {
                let _ = writeln!(text, ", ITS LOCK IS NOT FREE");
                continue;
            };
            let waiting = (queue.movable.len(), queue.pinned.len());
            let _ = writeln!(text, ", queued {} and {} local", waiting.0, waiting.1);
            for task in queue.roll.iter().filter(|t| !t.retired()) {
                kinds.entry(task.kind()).or_default()[0] += 1;
            }
            for task in queue.movable.iter().chain(&queue.pinned) {
                kinds.entry(task.reference().kind()).or_default()[1] += 1;
            }
        }
        let sources: usize = shared
            .event_drivers()
            .map(crate::moving_core::driver::Driver::count_sources)
            .sum();
        let timers: usize = shared
            .event_drivers()
            .map(crate::moving_core::driver::Driver::count_timers)
            .sum();
        let _ = write!(text, "sources: {sources}, timers: {timers}");
        if let Some(late) = shared
            .event_drivers()
            .filter_map(crate::moving_core::driver::Driver::overdue)
            .max()
        {
            let _ = write!(text, ", THE FIRST IS {late:?} LATE");
        }
        if let Some(seats) = &shared.seats {
            let _ = write!(text, ", places taken: {}", seats.used());
        }
        let _ = writeln!(text, "\ntasks, and how many of them are queued:");
        for (kind, [live, queued]) in kinds {
            let _ = writeln!(text, "  {live} ({queued}) {kind}");
        }
        text
    }
}

#[cfg(not(ritsu_core_model))]
fn turns(shared: &Shared) -> Vec<u32> {
    let turns = shared.workers.iter().map(|worker| &worker.turns);
    turns.map(|turn| turn.load(SeqCst)).collect()
}
