//! Rescue stalled runtimes without taking a worker seat. The adaptive clock
//! also asks sleepers to help when a peer's turn stops making progress.
use super::{
    arming::{waiting_work, Action, Cadence, State, Work},
    *,
};
#[cfg(feature = "runtime-debug")]
use crate::debug::locks::{self, Class};
use crate::sys::sync::Condvar;

// Only the baseline builder sets this at compile time; no runtime knob.
const FAST_LOOKS: u8 = match option_env!("RITSU_TRIAL_LOOKOUT_HOLD") {
    None => 8,
    Some(value) => match value.as_bytes() {
        b"8" => 8,
        b"16" => 16,
        b"100" => 100,
        _ => panic!("lookout trial hold must be 8, 16 or 100"),
    },
};

/// How much rest the clock counts, in milliseconds.
fn rested(adaptive: bool, elapsed: Duration) -> u8 {
    if adaptive {
        elapsed.as_millis().min(u8::MAX.into()) as u8
    } else {
        // Two full waits would exhaust the rescue allowance of the fixed clock.
        u8::MAX
    }
}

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
        runtime_lock!(&self.state, LookoutGate).enter();
    }

    pub(super) fn leave(&self) {
        #[cfg(feature = "counters")]
        crate::metrics::add(67, 1);
        let mut state = runtime_lock!(&self.state, LookoutGate);
        if state.leave() {
            #[cfg(feature = "counters")]
            crate::metrics::add(68, 1);
            self.bell.notify_one();
        }
    }

    pub(super) fn stop(&self) {
        let mut state = runtime_lock!(&self.state, LookoutGate);
        state.stop();
        self.bell.notify_one();
    }
}

impl Shared {
    pub(super) fn keep_watch(&self) {
        #[cfg(feature = "counters")]
        let _metrics = crate::metrics::register(usize::MAX);
        #[cfg(feature = "runtime-debug")]
        locks::watcher();
        let Lookout { state, bell } = &self.lookout;
        let mut scratch = None;
        let mut before = vec![0; self.workers.len()];
        let mut now = before.clone();
        let mut first = true;
        let mut cadence = Cadence::new(true);
        let adaptive = lookout_watches(self.watch);
        let mut gate = runtime_lock!(state, LookoutGate);
        let mut start = Instant::now();
        loop {
            let interval = Duration::from_millis(cadence.millis());
            while !gate.stopped {
                // No absolute deadline to overflow. Ignore spurious wakes.
                let left = interval.saturating_sub(start.elapsed());
                if left.is_zero() {
                    break;
                }
                #[cfg(feature = "runtime-debug")]
                locks::condvar_park(Class::LookoutGate);
                gate = bell.wait_timeout(gate, left).unwrap().0;
                #[cfg(feature = "runtime-debug")]
                locks::condvar_acquire(Class::LookoutGate);
                #[cfg(feature = "counters")]
                crate::metrics::Lookout::Wake.record();
            }
            start = Instant::now();
            for (turn, worker) in now.iter_mut().zip(&self.workers) {
                *turn = worker.turns.load(Relaxed);
            }
            let action = gate.look(&before, &now);
            #[cfg(feature = "counters")]
            if action != Action::Stop {
                crate::metrics::Lookout::Look.record();
            }
            let mut help = 0u64;
            let mut retry = false;
            match action {
                Action::Stop => return,
                Action::Rest => {
                    #[cfg(feature = "counters")]
                    crate::metrics::Lookout::Rest.record();
                    cadence.sampled(false, false, FAST_LOOKS);
                    while gate.resting {
                        #[cfg(feature = "runtime-debug")]
                        locks::condvar_park(Class::LookoutGate);
                        gate = bell.wait(gate).unwrap();
                        #[cfg(feature = "runtime-debug")]
                        locks::condvar_acquire(Class::LookoutGate);
                        #[cfg(feature = "counters")]
                        crate::metrics::Lookout::Wake.record();
                    }
                    // Age the remaining hold on departure; no timer runs in rest.
                    cadence.after_rest(rested(adaptive, start.elapsed()));
                    first = true;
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
                    gate = runtime_lock!(state, LookoutGate);
                }
                Action::Collect if !first && self.driver.duty.is_used() => {
                    let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch));
                    let _wakers = self.driver.rescue(batch);
                    drop(gate);
                    #[cfg(feature = "runtime-debug")]
                    batch.deliver_traced();
                    #[cfg(not(feature = "runtime-debug"))]
                    task::deliver(_wakers);
                    gate = runtime_lock!(state, LookoutGate);
                }
                _ => {}
            }
            std::mem::swap(&mut before, &mut now);
            #[cfg(feature = "counters")]
            {
                if help != 0 {
                    crate::metrics::Lookout::Find.record();
                }
                if retry {
                    crate::metrics::Lookout::Retry.record();
                }
            }
            cadence.sampled(help != 0, retry, FAST_LOOKS);
            first = false;
        }
    }
}

#[cfg(all(test, not(ritsu_model)))]
mod tests {
    use super::*;

    /// A stall right after a rest needs a baseline and one more look within 20 ms.
    #[test]
    fn the_fixed_clock_looks_early_after_every_rest() {
        let mut clock = Cadence::new(true);
        for rest in [0, 1, 8, 9, 255, 10_000] {
            // As in keep_watch, which never finds work on the fixed clock.
            for expected in [1, 10, 10] {
                assert_eq!(clock.millis(), expected, "before a rest of {rest} ms");
                clock.sampled(false, false, FAST_LOOKS);
            }
            clock.after_rest(rested(false, Duration::from_millis(rest)));
        }
    }

    #[test]
    fn the_adaptive_clock_counts_the_rest_it_had() {
        for (rest, counted) in [(0, 0), (8, 8), (255, 255), (10_000, 255)] {
            assert_eq!(rested(true, Duration::from_millis(rest)), counted);
        }
    }
}
