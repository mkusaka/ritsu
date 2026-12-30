//! Rescue stalled runtimes without taking a worker seat. Optionally also
//! ask a sleeper to help with unattended events or movable tasks.
use super::{
    arming::{Action, State},
    *,
};
use crate::sys::sync::Condvar;

const INTERVAL: Duration = Duration::from_millis(10);

pub(super) struct Lookout {
    state: Mutex<State>,
    bell: Condvar,
}

impl Lookout {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State::new()),
            bell: Condvar::new(),
        }
    }

    pub(super) fn enter(&self) {
        #[cfg(feature = "counters")]
        crate::metrics::add(67, 1);
        self.state.lock().unwrap().enter();
    }

    pub(super) fn leave(&self) {
        #[cfg(feature = "counters")]
        crate::metrics::add(67, 1);
        let mut state = self.state.lock().unwrap();
        if state.leave() {
            #[cfg(feature = "counters")]
            crate::metrics::add(68, 1);
            self.bell.notify_one();
        }
    }

    pub(super) fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        state.stop();
        self.bell.notify_one();
    }
}

impl Shared {
    pub(super) fn keep_watch(&self) {
        #[cfg(feature = "counters")]
        let _metrics = crate::metrics::register(usize::MAX);
        let Lookout { state, bell } = &self.lookout;
        let mut scratch = None;
        let mut before = vec![0; self.workers.len()];
        let mut now = before.clone();
        let mut first = true;
        let mut gate = state.lock().unwrap();
        let mut start = Instant::now();
        loop {
            // Sample startup (and the first turn out of rest) after one worker tick.
            // Otherwise two full waits can already exhaust the rescue allowance.
            let interval = if first { WATCH } else { INTERVAL };
            while !gate.stopped {
                // No absolute deadline to overflow. Ignore spurious wakes.
                let left = interval.saturating_sub(start.elapsed());
                if left.is_zero() {
                    break;
                }
                gate = bell.wait_timeout(gate, left).unwrap().0;
                #[cfg(feature = "counters")]
                crate::metrics::Lookout::Wake.record();
            }
            start = Instant::now();
            for (turn, worker) in now.iter_mut().zip(&self.workers) {
                *turn = worker.turns.load(Relaxed);
            }
            let action = gate.look(&before, &now);
            std::mem::swap(&mut before, &mut now);
            match action {
                Action::Stop => return,
                Action::Rest => {
                    while gate.resting {
                        gate = bell.wait(gate).unwrap();
                        #[cfg(feature = "counters")]
                        crate::metrics::Lookout::Wake.record();
                    }
                    // The next look is a new baseline, not a missed tick.
                    first = true;
                    start = Instant::now();
                    continue;
                }
                Action::Wait if lookout_watches(self.watch) && gate.sleepers < now.len() => {
                    drop(gate);
                    self.driver.attend(None);
                    // Publish even if a peer was awake at the sample but is about to sleep.
                    for worker in &self.workers {
                        let movable = worker.movable.load(Relaxed);
                        if movable != 0 && !self.driver.duty.is_asleep(worker.number) {
                            // The thief rechecks even a stale offer under the queue lock.
                            self.offer(Pile::behind(worker.number, movable));
                        }
                    }
                    gate = state.lock().unwrap();
                }
                Action::Collect if !first && self.driver.duty.is_used() => {
                    let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch));
                    let wakers = self.driver.rescue(batch);
                    drop(gate);
                    task::deliver(wakers);
                    gate = state.lock().unwrap();
                }
                _ => {}
            }
            first = false;
        }
    }
}
