//! Rescue stalled runtimes without taking a worker seat. The adaptive clock
//! also asks sleepers to help when a peer's turn stops making progress.
use super::{
    alarm_look::{AlarmLook, Enroll},
    arming::{waiting_work, Action, Cadence, State, Work},
    *,
};
#[cfg(all(feature = "runtime-debug", not(ritsu_core_model)))]
use crate::debug::locks::{self, Class};
use crate::moving_core::sys::{sync::Condvar, time::now as watch_now};

const FAST_LOOKS: u8 = 100;

/// How much rest the clock counts, in milliseconds.
fn rested(adaptive: bool, elapsed: Duration) -> u8 {
    if adaptive {
        elapsed.as_millis().min(u8::MAX.into()) as u8
    } else {
        // Two full waits would exhaust the rescue allowance of the fixed clock.
        u8::MAX
    }
}

#[cfg(not(ritsu_core_model))]
#[inline(always)]
fn since(start: Instant) -> Duration {
    start.elapsed()
}

#[cfg(ritsu_core_model = "shuttle")]
fn since(start: Instant) -> Duration {
    watch_now().duration_since(start)
}

// Shuttle has no timed condition wait. Allow an early return while exposing the deadline to the clock.
#[cfg(ritsu_core_model = "shuttle")]
fn wait_timeout<'a>(
    state: &'a Mutex<Gate>,
    gate: MutexGuard<'a, Gate>,
    deadline: Instant,
) -> MutexGuard<'a, Gate> {
    let due = ritsu_check::sim::Due::new(deadline);
    drop(gate);
    sys::thread::yield_now();
    drop(due);
    state.lock().unwrap()
}

struct Gate {
    clock: State,
    alarm: AlarmLook<Instant>,
}

pub(crate) struct Lookout {
    state: Mutex<Gate>,
    bell: Condvar,
    #[cfg(all(feature = "memory-check", not(ritsu_core_model)))]
    pub(super) started: std::sync::OnceLock<()>,
}

impl Lookout {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(Gate {
                clock: State::new(),
                alarm: AlarmLook::new(),
            }),
            bell: Condvar::new(),
            #[cfg(all(feature = "memory-check", not(ritsu_core_model)))]
            started: std::sync::OnceLock::new(),
        }
    }

    pub(super) fn enter(&self) {
        #[cfg(feature = "counters")]
        crate::moving_core::metrics::add(67, 1);
        runtime_lock!(&self.state, LookoutGate).clock.enter();
    }

    pub(super) fn leave(&self) {
        #[cfg(feature = "counters")]
        crate::moving_core::metrics::add(67, 1);
        let mut state = runtime_lock!(&self.state, LookoutGate);
        if state.clock.leave() {
            #[cfg(feature = "counters")]
            crate::moving_core::metrics::add(68, 1);
            self.bell.notify_one();
        }
    }

    pub(crate) fn enroll_alarm(&self, due: Instant, attend: impl FnOnce()) {
        let mut gate = runtime_lock!(&self.state, LookoutGate);
        if gate.alarm.covers(due) {
            return;
        }
        match gate.alarm.enroll(due) {
            Enroll::Waiting => {}
            Enroll::Shorten => {
                attend();
                self.bell.notify_one();
            }
            Enroll::Direct => {
                attend();
                self.cover_alarm(&mut gate, due);
            }
        }
    }

    fn cover_alarm(&self, gate: &mut Gate, due: Instant) {
        let was_resting = std::mem::take(&mut gate.clock.resting);
        if gate.alarm.cover(due) || was_resting {
            self.bell.notify_one();
        }
        gate.clock.quiet = false;
    }

    pub(crate) fn begin_event_wait(&self) {
        runtime_lock!(&self.state, LookoutGate)
            .alarm
            .begin_event_wait();
    }

    pub(crate) fn end_event_wait(&self, detach: impl FnOnce() -> Option<Instant>) {
        let mut gate = runtime_lock!(&self.state, LookoutGate);
        // Detach now and hand off the next deadline before returning to possible user code.
        let next = detach();
        gate.alarm.end_event_wait();
        if let Some(due) = next {
            self.cover_alarm(&mut gate, due);
        }
    }

    pub(super) fn stop(&self) {
        let mut state = runtime_lock!(&self.state, LookoutGate);
        state.alarm.leave_wait();
        state.clock.stop();
        self.bell.notify_one();
    }
}

impl Shared {
    pub(super) fn keep_watch(&self) {
        #[cfg(feature = "counters")]
        let _metrics = crate::moving_core::metrics::register(usize::MAX);
        #[cfg(all(feature = "runtime-debug", not(ritsu_core_model)))]
        locks::watcher();
        let Lookout { state, bell, .. } = &*self.lookout;
        let mut scratch = None;
        let mut before = vec![0; self.workers.len()];
        let mut now = before.clone();
        #[cfg(all(feature = "memory-check", not(ritsu_core_model)))]
        self.lookout.started.set(()).unwrap();
        let mut first = true;
        let mut cadence = Cadence::new(true);
        let hold = FAST_LOOKS;
        let adaptive = lookout_watches(self.watch);
        let mut gate = runtime_lock!(state, LookoutGate);
        let mut start = watch_now();
        loop {
            let interval = Duration::from_micros(cadence.micros());
            if interval < Duration::from_millis(1) {
                // Do not charge scanning or a callback against the short observation gap.
                start = watch_now();
            }
            let regular = later(start, interval);
            while !gate.clock.stopped {
                let at = watch_now();
                if gate.alarm.take_due(at) {
                    gate.alarm.leave_wait();
                    let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch));
                    let next = self.driver.rescue_alarms(batch);
                    gate.alarm.follow(next);
                    self.driver
                        .lookout_calling(!batch.pending_wakers().is_empty());
                    drop(gate);
                    task::deliver(batch.pending_wakers());
                    gate = runtime_lock!(state, LookoutGate);
                    self.driver.lookout_calling(false);
                    // A chain of due batches must not displace a regular patrol.
                    if watch_now() >= regular {
                        break;
                    }
                    continue;
                }
                if at >= regular {
                    break;
                }
                let due = gate.alarm.wait_until(regular);
                #[cfg(all(feature = "runtime-debug", not(ritsu_core_model)))]
                locks::condvar_park(Class::LookoutGate);
                #[cfg(not(ritsu_core_model))]
                let next = bell
                    .wait_timeout(gate, due.saturating_duration_since(at))
                    .unwrap()
                    .0;
                #[cfg(ritsu_core_model = "shuttle")]
                let next = wait_timeout(state, gate, due);
                gate = next;
                #[cfg(all(feature = "runtime-debug", not(ritsu_core_model)))]
                locks::condvar_acquire(Class::LookoutGate);
                #[cfg(feature = "counters")]
                crate::moving_core::metrics::Lookout::Wake.record();
            }
            gate.alarm.leave_wait();
            start = watch_now();
            for (turn, worker) in now.iter_mut().zip(&self.workers) {
                *turn = worker.turns.load(Relaxed);
            }
            if gate.alarm.pending() {
                gate.clock.quiet = false;
            }
            let action = gate.clock.look(&before, &now);
            #[cfg(feature = "counters")]
            if action != Action::Stop {
                crate::moving_core::metrics::Lookout::Look.record();
            }
            let mut help = 0u64;
            let mut retry = false;
            match action {
                Action::Stop => return,
                Action::Rest => {
                    #[cfg(feature = "counters")]
                    crate::moving_core::metrics::Lookout::Rest.record();
                    cadence.sampled(false, false, hold);
                    while gate.clock.resting {
                        #[cfg(all(feature = "runtime-debug", not(ritsu_core_model)))]
                        locks::condvar_park(Class::LookoutGate);
                        gate = bell.wait(gate).unwrap();
                        #[cfg(all(feature = "runtime-debug", not(ritsu_core_model)))]
                        locks::condvar_acquire(Class::LookoutGate);
                        #[cfg(feature = "counters")]
                        crate::moving_core::metrics::Lookout::Wake.record();
                    }
                    // Age the remaining hold on departure; no timer runs in rest.
                    cadence.after_rest(rested(adaptive, since(start)));
                    first = true;
                    std::mem::swap(&mut before, &mut now);
                    start = watch_now();
                    continue;
                }
                Action::Wait
                    if adaptive && gate.clock.sleepers > 0 && gate.clock.sleepers < now.len() =>
                {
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
                    let wakers = self.driver.rescue(batch);
                    self.driver.lookout_calling(!wakers.is_empty());
                    drop(gate);
                    task::deliver(wakers);
                    gate = runtime_lock!(state, LookoutGate);
                    self.driver.lookout_calling(false);
                }
                _ => {}
            }
            std::mem::swap(&mut before, &mut now);
            let found = help != 0;
            #[cfg(feature = "counters")]
            {
                if found {
                    crate::moving_core::metrics::Lookout::Find.record();
                }
                if retry {
                    crate::moving_core::metrics::Lookout::Retry.record();
                }
            }
            cadence.sampled(found, retry, hold);
            first = false;
        }
    }
}

#[cfg(all(test, not(ritsu_core_model)))]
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

    /// A lone task behind a blocked turn is not offered, so only a look finds it. The other worker
    /// sleeps whenever its look is due, and is awake whenever the lookout would sample it.
    #[cfg(not(miri))]
    #[test]
    fn a_worker_whose_naps_hide_from_the_lookout_still_helps() {
        use std::{future::poll_fn, sync::mpsc, thread::sleep};
        let here = || current().unwrap().home.worker;
        let runtime = Builder::new(2).build().unwrap();
        // The lookout that sees no sleeper at any sample.
        runtime.spawner().shared().lookout.stop();
        let (send, napper) = mpsc::channel();
        let naps = runtime.spawn(async move {
            crate::moving_core::local::spawn_local(poll_fn(move |context| {
                let _ = send.send((here(), context.waker().clone()));
                Poll::<()>::Pending
            }))
            .detach();
        });
        block_on(naps).unwrap();
        let limit = Duration::from_secs(10);
        let (home, mut waker) = napper.recv_timeout(limit).unwrap();
        let (moved, stuck) = loop {
            let (found, wait) = mpsc::channel();
            let (send, moved) = mpsc::channel();
            let stuck = runtime.spawn(async move {
                if here() == home {
                    return found.send(false).unwrap();
                }
                let child = async move { send.send(()).unwrap() };
                Spawner::current().unwrap().spawn(child).detach();
                found.send(true).unwrap();
                // Without help the test fails after this, and the runtime still ends.
                sleep(Duration::from_millis(1500));
            });
            if wait.recv_timeout(limit).unwrap() {
                break (moved, stuck);
            }
            block_on(stuck).unwrap();
        };
        // One look records the turn and the next one confirms it. The first can come from before.
        let helped = (0..100).any(|_| {
            sleep(2 * WATCH);
            waker.wake_by_ref();
            waker = napper.recv_timeout(limit).unwrap().1;
            moved.try_recv().is_ok()
        });
        assert!(helped && !stuck.is_finished(), "100 naps and no look");
        block_on(stuck).unwrap();
    }

    #[test]
    fn the_adaptive_clock_counts_the_rest_it_had() {
        for (rest, counted) in [(0, 0), (8, 8), (255, 255), (10_000, 255)] {
            assert_eq!(rested(true, Duration::from_millis(rest)), counted);
        }
    }
}
