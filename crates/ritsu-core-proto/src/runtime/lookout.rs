//! Rescue stalled runtimes without taking a worker seat. The adaptive clock
//! also asks sleepers to help when a peer's turn stops making progress.
use super::{
    arming::{waiting_work, Action, Cadence, State, Work},
    *,
};
use crate::sys::sync::Condvar;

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
        let mut cadence = Cadence::slow();
        let adaptive = lookout_watches(self.watch);
        let mut gate = state.lock().unwrap();
        let mut start = Instant::now();
        loop {
            // Sample startup (and the first turn out of rest) after one worker tick.
            // Otherwise two full waits can already exhaust the rescue allowance.
            let interval = Duration::from_millis(cadence.millis(first));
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
            let mut help = 0u64;
            let mut retry = false;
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
                    cadence = Cadence::slow();
                    std::mem::swap(&mut before, &mut now);
                    start = Instant::now();
                    continue;
                }
                Action::Wait if adaptive && gate.sleepers > 0 && gate.sleepers < now.len() => {
                    let asleep = self.driver.duty.sleepers();
                    for worker in &self.workers {
                        let w = worker.number;
                        let bit = 1 << w;
                        let available = asleep & bit == 0 && worker.movable.load(Relaxed) != 0;
                        match waiting_work(before[w], now[w], available) {
                            Work::Help => help |= bit,
                            Work::Retry => retry = true,
                            Work::None => {}
                        }
                    }
                    drop(gate);
                    let mut offers = help;
                    while offers != 0 {
                        let worker = offers.trailing_zeros() as usize;
                        offers &= offers - 1;
                        // A sampled singleton is enough to call; theft rechecks under the queue lock.
                        self.offer(Pile::behind(worker, 1));
                    }
                    self.driver.attend(None);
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
            std::mem::swap(&mut before, &mut now);
            cadence.sampled(help != 0, retry);
            first = false;
        }
    }
}
