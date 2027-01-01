//! Rescue stalled runtimes without taking a worker seat. The adaptive clock
//! also asks sleepers to help when a peer's turn stops making progress.
use super::{
    arming::{waiting_work, Action, Cadence, State, Work},
    *,
};
use crate::sys::sync::{atomic::AtomicU64, Condvar};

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

pub(super) struct Lookout {
    state: Mutex<State>,
    bell: Condvar,
    // Mutated and sampled only with the state lock held.
    parked_owners: AtomicU64,
}

impl Lookout {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State::new()),
            bell: Condvar::new(),
            parked_owners: AtomicU64::new(0),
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

    pub(super) fn enter_owner(&self, worker: usize) {
        let mut state = self.state.lock().unwrap();
        self.parked_owners
            .store(self.parked_owners.load(Relaxed) | (1 << worker), Relaxed);
        state.enter();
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
        if gate.stopped {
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
        } = &self.lookout;
        let mut scratch = None;
        let mut before = vec![0; self.workers.len()];
        let mut now = before.clone();
        let mut first = true;
        let mut cadence = Cadence::new(true);
        let owned = self.owns_events();
        let hold = if owned { 100 } else { FAST_LOOKS };
        let adaptive = lookout_watches(self.watch);
        let mut gate = state.lock().unwrap();
        let mut start = Instant::now();
        loop {
            let interval = Duration::from_micros(cadence.micros());
            if interval < Duration::from_millis(1) {
                // Do not charge scanning or a callback against the short observation gap.
                start = Instant::now();
            }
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
                    while gate.resting {
                        gate = bell.wait(gate).unwrap();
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
            // Let the lookout see the common deadline only after the batch is registered.
            {
                let shared = &here.home.shared;
                let _gate = shared.lookout.state.lock().unwrap();
                let due = later(sys::time::now(), Duration::from_millis(2));
                for _ in 0..CALLBACKS {
                    shared
                        .driver
                        .alarm(Some(here.home.worker), due, Waker::from(batch.clone()));
                }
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
    fn the_adaptive_clock_counts_the_rest_it_had() {
        for (rest, counted) in [(0, 0), (8, 8), (255, 255), (10_000, 255)] {
            assert_eq!(rested(true, Duration::from_millis(rest)), counted);
        }
    }
}
