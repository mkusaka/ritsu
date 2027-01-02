//! Rescue stalled runtimes without taking a worker seat. The adaptive clock
//! also asks sleepers to help when a peer's turn stops making progress.
use super::{
    alarm_look::{AlarmLook, Enroll},
    arming::{waiting_work, Action, Cadence, State, Work},
    *,
};
#[cfg(feature = "runtime-debug")]
use crate::debug::locks::{self, Class};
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
    pub(crate) fn new() -> Self {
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
        runtime_lock!(&self.state, LookoutGate).clock.enter();
    }

    pub(super) fn leave(&self) {
        #[cfg(feature = "counters")]
        crate::metrics::add(67, 1);
        let mut state = runtime_lock!(&self.state, LookoutGate);
        if state.clock.leave() {
            #[cfg(feature = "counters")]
            crate::metrics::add(68, 1);
            self.bell.notify_one();
        }
    }

    pub(super) fn enter_owner(&self, worker: usize) {
        let mut state = runtime_lock!(&self.state, LookoutGate);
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
        let mut state = runtime_lock!(&self.state, LookoutGate);
        self.parked_owners
            .store(self.parked_owners.load(Relaxed) & !(1 << worker), Relaxed);
        if state.clock.leave() {
            #[cfg(feature = "counters")]
            crate::metrics::add(68, 1);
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
        let gate = runtime_lock!(&self.lookout.state, LookoutGate);
        if gate.clock.stopped {
            return;
        }
        for driver in self.event_drivers() {
            if driver.duty.is_used() {
                driver.look_owned(&mut own.scratch);
                driver.collect(&mut own.scratch, true);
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
        #[cfg(feature = "runtime-debug")]
        locks::watcher();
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
                    // An earlier callback can block; do not leave a later alarm to it alone.
                    if next.is_some() {
                        self.driver.attend(None);
                    }
                    drop(gate);
                    task::deliver(batch.pending_wakers());
                    gate = runtime_lock!(state, LookoutGate);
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
                #[cfg(feature = "runtime-debug")]
                locks::condvar_park(Class::LookoutGate);
                #[cfg(not(ritsu_model))]
                let next = bell
                    .wait_timeout(gate, due.saturating_duration_since(at))
                    .unwrap()
                    .0;
                #[cfg(ritsu_model = "shuttle")]
                let next = wait_timeout(state, gate, due);
                gate = next;
                #[cfg(feature = "runtime-debug")]
                locks::condvar_acquire(Class::LookoutGate);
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
                gate.clock.quiet = false;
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
                        #[cfg(feature = "runtime-debug")]
                        locks::condvar_park(Class::LookoutGate);
                        gate = bell.wait(gate).unwrap();
                        #[cfg(feature = "runtime-debug")]
                        locks::condvar_acquire(Class::LookoutGate);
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
                    gate = runtime_lock!(state, LookoutGate);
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
                    gate = runtime_lock!(state, LookoutGate);
                    if !gate.alarm.event_waiting() {
                        self.driver.attend(None);
                    }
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

    #[cfg(all(feature = "replacement-candidate", not(miri)))]
    #[test]
    #[ignore = "the candidate splits the due batch across the lookout and a worker; this fixture blocks both"]
    fn a_due_timer_batch_delays_shared_help_beyond_one_callback_budget() {
        use std::{
            sync::mpsc,
            task::{Wake, Waker},
            thread,
        };

        const CALLBACKS: usize = 128;
        const COST: Duration = Duration::from_millis(1);
        const LIMIT: Duration = Duration::from_secs(10);

        struct Batch {
            entered: mpsc::Sender<bool>,
            release: Mutex<mpsc::Receiver<()>>,
            completed: mpsc::Sender<(Instant, Duration, bool)>,
            times: Mutex<Vec<Duration>>,
            shared: std::sync::Weak<Shared>,
            victim: usize,
        }
        impl Wake for Batch {
            fn wake(self: std::sync::Arc<Self>) {
                let start = Instant::now();
                if self.times.lock().unwrap().is_empty() {
                    let lookout = thread::current()
                        .name()
                        .is_some_and(|n| n.ends_with("-lookout"));
                    let _ = self.entered.send(lookout);
                    let _ = self.release.lock().unwrap().recv_timeout(LIMIT);
                }
                while start.elapsed() < COST {
                    thread::yield_now();
                }
                let mut times = self.times.lock().unwrap();
                times.push(start.elapsed());
                if times.len() == CALLBACKS {
                    let shared = self.shared.upgrade().unwrap();
                    let waiting = shared.workers[self.victim].lock().queue.movable() == 1;
                    let _ = self.completed.send((
                        Instant::now(),
                        *times.iter().max().unwrap(),
                        waiting,
                    ));
                }
            }
        }

        let runtime = Builder::new(2)
            .replacement_candidate(false)
            .build()
            .unwrap();
        let spawner = runtime.spawner();
        let shared = spawner.shared();
        let wait_for = |ready: &dyn Fn() -> bool| {
            let deadline = Instant::now() + LIMIT;
            while !ready() {
                assert!(Instant::now() < deadline, "fixture made no progress");
                thread::yield_now();
            }
        };
        wait_for(&|| (0..2).all(|w| shared.driver.duty.is_parked(w)));
        let (let_park, hold) = mpsc::channel::<()>();
        let (started, ready) = mpsc::channel();
        let helper = runtime.spawn(async move {
            started.send(current().unwrap().home.worker).unwrap();
            let _ = hold.recv_timeout(LIMIT);
        });
        let worker = ready.recv_timeout(LIMIT).unwrap();

        let (entered, in_callback) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (completed, drained) = mpsc::channel();
        let batch = std::sync::Arc::new(Batch {
            entered,
            release: Mutex::new(gate),
            completed,
            times: Mutex::default(),
            shared: Arc::downgrade(&spawner.0[0].shared),
            victim: 1 - worker,
        });
        let (publish, publish_now) = mpsc::channel::<()>();
        let (queued, child) = mpsc::channel();
        let (finish_owner, hold_owner) = mpsc::channel::<()>();
        let owner = runtime.spawn(async move {
            let here = current().unwrap();
            assert_eq!(here.home.worker, batch.victim);
            // Enrollment takes the lookout gate itself. Use one future deadline for the batch.
            let due = later(sys::time::now(), Duration::from_millis(250));
            for _ in 0..CALLBACKS {
                here.home.shared.driver.alarm(
                    Some(here.home.worker),
                    due,
                    Waker::from(batch.clone()),
                );
            }
            if publish_now.recv_timeout(LIMIT).is_ok() {
                let child = Spawner::current()
                    .unwrap()
                    .spawn(async { current().unwrap().home.worker });
                let _ = queued.send((Instant::now(), child));
                let _ = hold_owner.recv_timeout(LIMIT);
            }
        });
        assert!(in_callback.recv_timeout(LIMIT).unwrap());
        let_park.send(()).unwrap();
        block_on(helper).unwrap();
        wait_for(&|| shared.driver.duty.is_parked(worker));
        publish.send(()).unwrap();
        let (since, child) = child.recv_timeout(LIMIT).unwrap();
        release.send(()).unwrap();
        let (last, longest, waiting) = drained.recv_timeout(LIMIT).unwrap();
        assert!(waiting, "the child left before the timer batch drained");
        assert!(last.duration_since(since) >= (CALLBACKS as u32 - 1) * COST);
        println!(
            "{CALLBACKS} callbacks; longest {longest:?}; child still waiting after {:?}",
            last.duration_since(since)
        );
        wait_for(&|| child.is_finished());
        assert_eq!(block_on(child).unwrap(), worker);
        finish_owner.send(()).unwrap();
        block_on(owner).unwrap();
    }

    #[cfg(all(feature = "replacement-candidate", not(miri)))]
    #[test]
    #[ignore = "the candidate reads the clock on every turn; this fixture requires a turn without a read"]
    fn a_called_helper_can_run_local_work_without_searching_the_offer() {
        use std::{sync::mpsc, thread};

        const LIMIT: Duration = Duration::from_secs(10);
        let runtime = Builder::new(3)
            .replacement_candidate(false)
            .build()
            .unwrap();
        let spawner = runtime.spawner();
        let shared = spawner.shared();
        // Drive two confirmed samples explicitly so a later real sample cannot
        // repair the handoff before we inspect it. Worker patrols remain on.
        shared.lookout.stop();
        let parked = |w| {
            let end = Instant::now() + LIMIT;
            while !shared.driver.duty.is_parked(w) {
                assert!(Instant::now() < end, "worker {w} did not park");
                thread::yield_now();
            }
        };
        for w in 0..3 {
            parked(w);
        }

        let (first, registered) = mpsc::channel();
        let (ran, local) = mpsc::channel();
        let (finish_local, hold_local) = mpsc::channel::<()>();
        runtime
            .spawn(async move {
                let mut first = Some(first);
                crate::local::spawn_local(std::future::poll_fn(move |cx| {
                    if let Some(first) = first.take() {
                        first.send(cx.waker().clone()).unwrap();
                        return Poll::Pending;
                    }
                    let _ = ran.send(current().unwrap().home.worker);
                    let _ = hold_local.recv_timeout(LIMIT);
                    Poll::Ready(())
                }))
                .detach();
            })
            .detach();
        let waker = registered.recv_timeout(LIMIT).unwrap();
        parked(0);

        let (queued, child) = mpsc::channel();
        let (finish_owner, hold_owner) = mpsc::channel::<()>();
        let owner = spawner.start(
            async move {
                let child = Spawner::current()
                    .unwrap()
                    .spawn(async { current().unwrap().home.worker });
                let _ = queued.send(child);
                let _ = hold_owner.recv_timeout(LIMIT);
            },
            &spawner.0[2],
            false,
            None,
            false,
            Kind::Task,
        );
        let child = child.recv_timeout(LIMIT).unwrap();

        let mut state = State::new();
        state.enter();
        state.enter();
        let turns = std::array::from_fn::<_, 3, _>(|w| shared.workers[w].turns.load(Relaxed));
        // No clock read on the next loop: at most the post-nap patrol runs,
        // and this helper has not yet seen the owner's new turn.
        assert!(!turns[0].wrapping_add(1).is_multiple_of(READ_CLOCK));
        let owner_turn = turns[2];
        assert_eq!(state.look(&turns, &turns), Action::Wait);
        assert_eq!(waiting_work(owner_turn, owner_turn, true), Work::Help);
        let mut need = shared.driver.duty.offer(Pile::behind(2, 1));
        let claim = shared.driver.duty.call(&mut need).unwrap();
        // This does not ring worker 0: the claim already took its asleep bit.
        // The queued runnable is pinned, so it creates no movable offer.
        waker.wake();
        shared.wake(claim);
        assert_eq!(local.recv_timeout(LIMIT).unwrap(), 0);
        assert!(shared.driver.duty.is_parked(1));
        assert_eq!(shared.workers[2].lock().queue.movable(), 1);

        assert_eq!(state.look(&turns, &turns), Action::Wait);
        shared.offer(Pile::behind(2, 1));
        assert_eq!(block_on(child).unwrap(), 1);
        assert!(!owner.is_finished());
        finish_local.send(()).unwrap();
        finish_owner.send(()).unwrap();
        block_on(owner).unwrap();
    }

    #[test]
    fn the_last_sleeper_leaving_clears_rest_and_quiet() {
        let lookout = Lookout::new();
        lookout.enter();
        {
            let mut gate = lookout.state.lock().unwrap();
            assert_eq!(gate.clock.look(&[0], &[0]), Action::Wait);
            assert_eq!(gate.clock.look(&[0], &[0]), Action::Rest);
        }
        lookout.leave();
        let mut gate = lookout.state.lock().unwrap();
        assert_eq!(gate.clock.sleepers, 0);
        assert!(!gate.clock.resting && !gate.clock.quiet);
        assert_eq!(gate.clock.look(&[0], &[0]), Action::Collect);
        drop(gate);

        lookout.enter_owner(2);
        assert_eq!(lookout.parked_owners.load(Relaxed), 1 << 2);
        lookout.leave_owner(2);
        assert_eq!(lookout.parked_owners.load(Relaxed), 0);
    }

    #[cfg(feature = "replacement-candidate")]
    #[test]
    fn covering_a_timer_publishes_the_existing_minimum() {
        let lookout = Arc::new(Lookout::new());
        let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
        let due = sys::time::now() + Duration::from_secs(60);
        let alarm = driver.alarm(Some(0), due, Waker::noop().clone());
        let driver = driver.with_alarm_lookout(lookout.clone());
        assert!(!lookout.state.lock().unwrap().alarm.pending());
        driver.cover_first();
        assert_eq!(
            lookout.state.lock().unwrap().alarm.wait_until(due + WATCH),
            due
        );
        driver.cancel(alarm);
    }

    #[test]
    fn the_adaptive_clock_counts_the_rest_it_had() {
        for (rest, counted) in [(0, 0), (8, 8), (255, 255), (10_000, 255)] {
            assert_eq!(rested(true, Duration::from_millis(rest)), counted);
        }
    }
}
