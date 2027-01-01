//! Rescue stalled runtimes without taking a worker seat. The adaptive clock
//! also asks sleepers to help when a peer's turn stops making progress.
use super::{
    alarm_look::AlarmLook,
    arming::{waiting_work, Action, Cadence, State, Work},
    *,
};
use crate::sys::{
    sync::{atomic::AtomicU64, Condvar},
    time::now as watch_now,
};

// Only the baseline builder sets this at compile time; no runtime knob.
const FAST_LOOKS: u8 = match option_env!("RITSU_TRIAL_LOOKOUT_HOLD") {
    None => {
        if cfg!(feature = "replacement-candidate") {
            100
        } else {
            8
        }
    }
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

#[cfg(not(ritsu_model))]
#[inline(always)]
fn since(start: Instant) -> Duration {
    start.elapsed()
}

#[cfg(ritsu_model = "shuttle")]
fn since(start: Instant) -> Duration {
    watch_now().duration_since(start)
}

// Shuttle has no timed condition wait. Allow an early return while exposing the deadline to the clock.
#[cfg(ritsu_model = "shuttle")]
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
    // Mutated and sampled only with the state lock held.
    parked_owners: AtomicU64,
}

impl Lookout {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(Gate {
                clock: State::new(),
                alarm: AlarmLook::new(),
            }),
            bell: Condvar::new(),
            parked_owners: AtomicU64::new(0),
        }
    }

    pub(super) fn enter(&self) {
        #[cfg(feature = "counters")]
        crate::metrics::add(67, 1);
        self.state.lock().unwrap().clock.enter();
    }

    pub(super) fn leave(&self) {
        #[cfg(feature = "counters")]
        crate::metrics::add(67, 1);
        let mut state = self.state.lock().unwrap();
        if state.clock.leave() {
            #[cfg(feature = "counters")]
            crate::metrics::add(68, 1);
            self.bell.notify_one();
        }
    }

    pub(super) fn enter_owner(&self, worker: usize) {
        let mut state = self.state.lock().unwrap();
        self.parked_owners
            .store(self.parked_owners.load(Relaxed) | (1 << worker), Relaxed);
        state.clock.enter();
        drop(state);
        #[cfg(feature = "counters")]
        crate::metrics::add(67, 1);
    }

    pub(super) fn leave_owner(&self, worker: usize) {
        #[cfg(feature = "counters")]
        crate::metrics::add(67, 1);
        let mut state = self.state.lock().unwrap();
        self.parked_owners
            .store(self.parked_owners.load(Relaxed) & !(1 << worker), Relaxed);
        if state.clock.leave() {
            #[cfg(feature = "counters")]
            crate::metrics::add(68, 1);
            self.bell.notify_one();
        }
    }

    pub(crate) fn enroll_alarm(&self, due: Instant, attend: impl FnOnce()) {
        let mut gate = self.state.lock().unwrap();
        if gate.alarm.event_waiting() {
            return;
        }
        // A lookout in a callback cannot promise a deadline. A sleeping one can.
        if !gate.alarm.waiting() {
            attend();
        }
        if !gate.alarm.covers(due) {
            self.cover_alarm(&mut gate, due);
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
        self.state.lock().unwrap().alarm.begin_event_wait();
    }

    pub(crate) fn end_event_wait(&self, detach: impl FnOnce() -> Option<Instant>) {
        let mut gate = self.state.lock().unwrap();
        // Detach now and hand off the next deadline before returning to possible user code.
        let next = detach();
        gate.alarm.end_event_wait();
        if let Some(due) = next {
            self.cover_alarm(&mut gate, due);
        }
    }

    pub(super) fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        state.alarm.leave_wait();
        state.clock.stop();
        self.bell.notify_one();
    }
}

impl Shared {
    /// Only on split queues: a busy look cannot consume a park or alarm edge.
    #[cfg(all(feature = "few-cpus", target_os = "linux"))]
    pub(super) fn sweep(
        &self,
        own: &mut Own,
        place: &mut Me,
        again: &mut Option<Runnable<Header>>,
    ) {
        #[cfg(feature = "counters")]
        crate::metrics::add(73, 1);
        // As for rescue, stop acknowledges the last detach before closing drivers.
        let gate = self.lookout.state.lock().unwrap();
        if gate.clock.stopped {
            return;
        }
        for driver in self.event_drivers() {
            if driver.duty.is_used() {
                driver.look_owned(&mut own.scratch);
                driver.collect(&mut own.scratch);
            }
        }
        drop(gate);
        let wakers = own.scratch.pending_wakers();
        if wakers.is_empty() {
            return;
        }
        self.measure();
        self.driver.duty.found(place);
        let worker = &self.workers[own.me];
        // A foreign waker can block. Publish the self-wake before calling any.
        let yielded = again.take_if(|t| !t.header().pinned).map(|task| {
            let id = task.reference();
            let mut locked = worker.lock();
            locked.push(task).by_itself();
            let left = locked.queue.movable();
            drop(locked);
            self.offer(Pile::behind(own.me, left));
            id
        });
        // Deliver here, without scattering the first read to another worker.
        task::deliver(wakers);
        if let Some(id) = yielded {
            let mut locked = worker.lock();
            let queue = &mut locked.queue.movable;
            // Let this batch precede the next compute turn, never bypass an older head.
            if queue.len() > 1 && queue.front().is_some_and(|t| id.is(t)) {
                queue.rotate_left(1);
            }
        }
    }

    pub(super) fn keep_watch(&self) {
        #[cfg(feature = "counters")]
        let _metrics = crate::metrics::register(usize::MAX);
        let Lookout {
            state,
            bell,
            parked_owners,
        } = &*self.lookout;
        let mut scratch = None;
        let mut before = vec![0; self.workers.len()];
        let mut now = before.clone();
        let mut first = true;
        let mut cadence = Cadence::new(true);
        let owned = self.owns_events();
        let hold = if owned { 100 } else { FAST_LOOKS };
        let adaptive = lookout_watches(self.watch);
        let mut gate = state.lock().unwrap();
        let mut start = watch_now();
        loop {
            // A shared worker can register a timer and block in the same poll.
            let interval = if cfg!(feature = "replacement-candidate") && adaptive && !owned {
                WATCH
            } else {
                Duration::from_micros(cadence.micros())
            };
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
                    // An earlier callback can block; do not leave a later alarm to it alone.
                    if next.is_some() {
                        self.driver.attend(None);
                    }
                    drop(gate);
                    task::deliver(batch.pending_wakers());
                    gate = state.lock().unwrap();
                    if watch_now() >= regular {
                        break;
                    }
                    continue;
                }
                if at >= regular {
                    break;
                }
                let due = gate.alarm.wait_until(regular);
                #[cfg(not(ritsu_model))]
                let next = bell
                    .wait_timeout(gate, due.saturating_duration_since(at))
                    .unwrap()
                    .0;
                #[cfg(ritsu_model = "shuttle")]
                let next = wait_timeout(state, gate, due);
                gate = next;
                #[cfg(feature = "counters")]
                crate::metrics::Lookout::Wake.record();
            }
            gate.alarm.leave_wait();
            start = watch_now();
            for (turn, worker) in now.iter_mut().zip(&self.workers) {
                *turn = worker.turns.load(Relaxed);
            }
            // A deadline promised before the last worker parked is still owed.
            if gate.alarm.pending() {
                if self.driver.duty.is_used() {
                    gate.clock.quiet = false;
                    if gate.clock.sleepers == now.len() {
                        self.driver.attend(None);
                    }
                } else {
                    // The last timer was cancelled without another queue wait.
                    gate.alarm.follow(None);
                }
            }
            let action = gate.clock.look(&before, &now);
            #[cfg(feature = "counters")]
            if action != Action::Stop {
                crate::metrics::Lookout::Look.record();
            }
            let mut help = 0u64;
            let mut retry = false;
            let mut found_io = false;
            match action {
                Action::Stop => return,
                Action::Rest => {
                    #[cfg(feature = "counters")]
                    crate::metrics::Lookout::Rest.record();
                    cadence.sampled(false, false, hold);
                    while gate.clock.resting {
                        gate = bell.wait(gate).unwrap();
                        #[cfg(feature = "counters")]
                        crate::metrics::Lookout::Wake.record();
                    }
                    // Age the remaining hold on departure; no timer runs in rest.
                    cadence.after_rest(rested(adaptive, since(start)));
                    first = true;
                    std::mem::swap(&mut before, &mut now);
                    start = watch_now();
                    continue;
                }
                Action::Wait | Action::Collect if owned => {
                    let asleep = parked_owners.load(Relaxed);
                    for (w, driver) in self.shards.iter().enumerate() {
                        let bit = 1 << w;
                        if asleep & bit != 0 {
                            continue;
                        }
                        let used = driver.duty.is_used();
                        let movable = self.workers[w].movable.load(Relaxed) != 0;
                        if first || before[w] != now[w] {
                            retry |= used || movable;
                            continue;
                        }
                        if movable {
                            help |= bit;
                        }
                        if used {
                            let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch));
                            driver.rescue(batch);
                        }
                    }
                    // An owner enters the park gate before it can owe a queue ring.
                    // Release it before publishing work or invoking foreign wakers.
                    drop(gate);
                    let mut offers = help;
                    while offers != 0 {
                        let worker = offers.trailing_zeros() as usize;
                        offers &= offers - 1;
                        self.offer(Pile::behind(worker, 1));
                    }
                    if let Some(batch) = &mut scratch {
                        let wakers = batch.pending_wakers();
                        found_io = !wakers.is_empty();
                        task::deliver(wakers);
                    }
                    gate = state.lock().unwrap();
                }
                Action::Wait
                    if adaptive && gate.clock.sleepers > 0 && gate.clock.sleepers < now.len() =>
                {
                    let asleep = self.driver.duty.sleepers();
                    let mut stalled = false;
                    for worker in &self.workers {
                        let w = worker.number;
                        let bit = 1 << w;
                        stalled |= asleep & bit == 0 && before[w] == now[w];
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
                    gate = state.lock().unwrap();
                    if (stalled || !cfg!(feature = "replacement-candidate"))
                        && !gate.alarm.event_waiting()
                    {
                        self.driver.attend(None);
                    }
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
            let found = help != 0 || found_io;
            #[cfg(feature = "counters")]
            {
                if found {
                    crate::metrics::Lookout::Find.record();
                }
                if retry {
                    crate::metrics::Lookout::Retry.record();
                }
            }
            cadence.sampled(found, retry, hold);
            first = false;
        }
    }
}

#[cfg(all(test, not(ritsu_model)))]
mod tests {
    use super::*;

    #[test]
    fn the_next_tick_covers_a_blocking_registrar_without_calling_a_peer() {
        let lookout = Lookout::new();
        let start = watch_now();
        let tick = later(start, WATCH);
        let mut gate = lookout.state.lock().unwrap();
        assert_eq!(gate.alarm.wait_until(tick), tick);
        drop(gate);
        for due in [later(tick, WATCH), tick, start] {
            lookout.enroll_alarm(due, || panic!("two covers requested"));
            let mut gate = lookout.state.lock().unwrap();
            assert_eq!(gate.alarm.wait_until(later(tick, WATCH)), due);
        }
    }

    #[test]
    fn an_event_wait_covers_alarms_and_hands_them_back_before_leaving() {
        let lookout = Lookout::new();
        let due = later(watch_now(), Duration::from_millis(1));
        lookout.begin_event_wait();
        lookout.enroll_alarm(due, || panic!("already covered by the event wait"));
        {
            let mut gate = lookout.state.lock().unwrap();
            assert!(!gate.alarm.pending());
            gate.clock.resting = true;
        }
        lookout.end_event_wait(|| Some(due));
        let mut gate = lookout.state.lock().unwrap();
        assert!(
            !gate.clock.resting,
            "the replacement cover cannot stay at rest"
        );
        assert_eq!(
            gate.alarm.wait_until(later(due, Duration::from_millis(10))),
            due
        );
    }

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
    #[cfg(all(feature = "adaptive-lookout", not(miri)))]
    #[test]
    fn a_worker_whose_naps_hide_from_the_lookout_still_helps() {
        use std::{future::poll_fn, sync::mpsc, thread::sleep};
        let here = || current().unwrap().home.worker;
        let runtime = Builder::new(2).build().unwrap();
        // The lookout that sees no sleeper at any sample.
        runtime.spawner().shared().lookout.stop();
        let (send, napper) = mpsc::channel();
        let naps = runtime.spawn(async move {
            crate::local::spawn_local(poll_fn(move |context| {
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
