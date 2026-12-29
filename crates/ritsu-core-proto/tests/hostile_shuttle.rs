//! Random programs in which code of the user stops anywhere: in a poll, a destructor or a waker of
//! a timer, a socket, a place in the runtime or a join. Nothing here knows how the scheduler works.
//! It states what the documentation promises beside such code. See docs/checking.md.
#![cfg(not(miri))]
use ritsu_check::{
    hostile::{
        Gate,
        Pace::{self, Slow, Stops},
        When::{self, Called, Dropped},
    },
    sim::{Clock, Faults, Socket, World},
    simulate, simulate_stalls, Rng,
};
use ritsu_core_shuttle::{
    runtime::{block_on, Builder, Runtime, Spawner},
    source::{sleep, Io, Side},
};
use shuttle::thread;
use std::{
    future::{pending, poll_fn, Future},
    pin::Pin,
    // Shuttle does not switch here.
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc, Mutex,
    },
    task::{Context, Poll},
    time::Duration,
};

const CALM: Faults = Faults {
    late: 0,
    repeated: 0,
    lost: 0,
    spurious: 0,
    short: 0,
};

type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

async fn yield_now() {
    let mut first = true;
    poll_fn(|context| {
        if std::mem::take(&mut first) {
            context.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(())
    })
    .await
}

/// Counts the futures that have not been destroyed.
struct Alive(Arc<AtomicUsize>);
impl Alive {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, SeqCst);
        Self(count.clone())
    }
}
impl Drop for Alive {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

/// Code that never stops. It ends only if it is polled again after each wake and gets the results
/// of its children.
fn free(seed: u64, sleeps: bool, alive: &Arc<AtomicUsize>) -> Work {
    let (guard, alive) = (Alive::new(alive), alive.clone());
    Box::pin(async move {
        let _guard = guard;
        let mut rng = Rng::new(seed);
        for _ in 0..1 + rng.below(4) {
            match rng.below(if sleeps { 4 } else { 3 }) {
                0 | 1 => {
                    for _ in 0..rng.below(12) {
                        yield_now().await;
                    }
                }
                2 => {
                    let (guard, turns) = (Alive::new(&alive), rng.below(6));
                    let child = Spawner::current().unwrap().spawn(async move {
                        let _guard = guard;
                        for _ in 0..turns {
                            yield_now().await;
                        }
                    });
                    // A full runtime refuses it, and that is a result too.
                    let _ = child.await;
                }
                _ => sleep(Duration::from_micros(rng.below(2500) as u64)).await,
            }
        }
    })
}

/// Where code of the user is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Poll,
    /// The destructor of a future that is cancelled.
    Future,
    /// The destructor of a result that nobody takes.
    Output,
    Timer(When),
    /// It is due after the end of the program.
    LateTimer(When),
    Socket(When),
    /// Waits for a place in a full runtime.
    Seat(When),
    Join(When),
}
use Place::*;

/// The driver calls these wakers, or drops the last clone.
const DRIVER: [Place; 5] = [
    Timer(Called),
    Timer(Dropped),
    LateTimer(Called),
    Socket(Called),
    Socket(Dropped),
];
/// Wakers of the line in front of a full runtime.
const LINE: [Place; 2] = [Seat(Called), Seat(Dropped)];
/// These stop in a turn of a task.
const TURN: [Place; 5] = [Poll, Future, Output, LateTimer(Dropped), Join(Called)];
/// The waker can lie in the memory of the task when its last reference goes.
const MEMORY: [Place; 1] = [Join(Dropped)];

/// One program.
struct Program {
    world: World,
    rng: Rng,
    runtime: Runtime,
    gate: Gate,
    alive: Arc<AtomicUsize>,
    /// The runtime has got all of its tasks.
    full: Arc<AtomicBool>,
    handles: Vec<ritsu_core_shuttle::task::Handle<()>>,
    // What keeps wakers registered.
    kept: Vec<Work>,
    peers: Vec<Socket>,
}

impl Program {
    fn spawn(&mut self, work: impl Future<Output = ()> + Send + 'static) {
        let guard = Alive::new(&self.alive);
        self.handles.push(self.runtime.spawn(async move {
            let _guard = guard;
            work.await;
        }));
    }

    /// Poll it once with a waker that stops.
    fn wait(&mut self, when: When, pace: Pace, mut future: Work) {
        let waker = self.gate.waker(when, pace);
        if when == Called {
            self.runtime.block_on(poll_fn(|_| {
                let _ = future.as_mut().poll(&mut Context::from_waker(&waker));
                Poll::Ready(())
            }));
            return self.kept.push(future);
        }
        // Any clone can be the last one, so all of this happens on workers.
        let (turns, full) = (self.rng.below(8), self.full.clone());
        self.spawn(async move {
            let (mut future, waker) = (future, waker);
            while !full.load(SeqCst) {
                // Shuttle prefers some threads until they yield, and a turn alone does not.
                thread::yield_now();
                yield_now().await;
            }
            let _ = future.as_mut().poll(&mut Context::from_waker(&waker));
            drop(waker);
            for _ in 0..turns {
                yield_now().await;
            }
            drop(future);
        });
    }

    /// Put code that stops into one place.
    fn occupy(&mut self, place: Place, pace: Pace) {
        let gate = self.gate.clone();
        match place {
            Poll => self.spawn(async move { gate.pass(pace) }),
            // Inside of a task, because these can also be destroyed by whoever lets go of them.
            Future => {
                let guard = gate.guard(pace);
                self.spawn(async move {
                    let task = async move {
                        let _guard = guard;
                        pending::<()>().await
                    };
                    let task = Spawner::current().unwrap().spawn(task);
                    yield_now().await;
                    drop(task);
                });
            }
            Output => {
                let guard = gate.guard(pace);
                self.spawn(async move {
                    let task = Spawner::current().unwrap().spawn(async move { guard });
                    task.detach();
                });
            }
            Timer(when) => {
                let after = Duration::from_micros(self.rng.below(2000) as u64);
                self.wait(when, pace, Box::pin(sleep(after)));
            }
            LateTimer(when) => {
                self.wait(when, pace, Box::pin(sleep(Duration::from_secs(3600))));
            }
            Socket(when) => {
                let (one, two) = self.world.pair(2);
                let mut one = Io::new(one);
                let read = Box::pin(async move {
                    let read = |socket: &ritsu_check::sim::Socket| socket.try_read(&mut [0; 1]);
                    let _ = poll_fn(|context| one.poll_io(context, Side::Read, None, read)).await;
                });
                self.wait(when, pace, read);
                if when == Called {
                    two.try_write(&[1]).unwrap();
                }
                self.peers.push(two);
            }
            Join(when) => {
                let work = free(self.rng.bits(), false, &self.alive);
                let task = self.runtime.spawn(work);
                self.wait(when, pace, Box::pin(async move { drop(task.await) }));
            }
            Seat(when) => {
                let (spawner, guard) = (self.runtime.spawner(), Alive::new(&self.alive));
                let task = async move { drop(guard) };
                let wait = async move { spawner.spawn_wait(task).await.detach() };
                self.wait(when, pace, Box::pin(wait));
            }
        }
    }
}

/// Code stops only in `places`, and is slow in any. `end` is a shutdown in the middle.
fn program(world: &World, mut rng: Rng, places: &[&[Place]], end: bool) {
    let workers = 2 + rng.below(3);
    // Without the shutdown one worker at least is left for the others.
    let stops = 1 + rng.below(if end { workers } else { workers - 1 });
    let slow = rng.below(3);
    // Without a limit nobody waits in the line, and `spawn_wait` is a spawn.
    let full = places == [&LINE[..]] || rng.below(3) == 0;
    let pick = |rng: &mut Rng, from: &[&[Place]]| {
        let mut from = from.concat();
        from.retain(|place| full || !LINE.contains(place));
        from[rng.below(from.len())]
    };
    let stopped = (0..stops).map(|_| (pick(&mut rng, places), Stops));
    let mut places: Vec<_> = stopped.collect();
    for _ in 0..slow {
        let place = pick(&mut rng, &[&TURN, &MEMORY, &DRIVER, &LINE]);
        places.push((place, Slow(rng.below(200))));
    }
    // What a look at the driver has found is told in turn. So whoever waits for a timer may wait
    // for a waker that stops, and this is documented.
    let sleeps = !(places.iter()).any(|(place, pace)| *pace == Stops && DRIVER.contains(place));
    let tasks = 1 + rng.below(5);
    let mut builder = Builder::new(workers);
    if full {
        // Room for the tasks and for some children.
        builder = builder.limit(2 * (tasks + places.len()) + rng.below(8));
    }
    let runtime = builder.build().unwrap();
    let spawner = runtime.spawner();
    let clock = Clock::start(world, move || spawner.state());
    let mut program = Program {
        world: world.clone(),
        rng: Rng::new(rng.bits()),
        runtime,
        gate: Gate::simulated(),
        alive: Arc::default(),
        full: Arc::default(),
        handles: Vec::new(),
        kept: Vec::new(),
        peers: Vec::new(),
    };
    let about = format!("{workers} workers, {tasks} tasks, {places:?}, full {full}");
    clock.expect(format!("code outside is not held up. {about}"));
    let judged: Vec<_> = (0..tasks)
        .map(|_| {
            let work = free(rng.bits(), sleeps, &program.alive);
            program.runtime.spawn(work)
        })
        .collect();
    // These come to the end of the line of a full runtime. The others need a place first.
    let (lined, others): (Vec<_>, Vec<_>) =
        places.iter().partition(|(place, _)| *place == Seat(Called));
    for &(place, pace) in others {
        program.occupy(place, pace);
    }
    let mut fill = Vec::new();
    while full && fill.len() < 100 {
        let task = program.runtime.spawn(pending::<()>());
        if task.is_finished() {
            break;
        }
        fill.push(task);
    }
    for &(place, pace) in lined {
        program.occupy(place, pace);
    }
    program.full.store(true, SeqCst);
    // Now some of them get a place.
    fill.truncate(rng.below(fill.len() + 1));
    program.handles.extend(fill);
    if end {
        for _ in 0..rng.below(40) {
            thread::yield_now();
        }
        clock.expect(format!("a shutdown returns by its limit. {about}"));
        if rng.below(2) == 0 {
            // Shuttle has no time limits, so this stands for a shutdown with a longer one.
            program.runtime.spawner().close();
            for _ in 0..rng.below(300) {
                thread::yield_now();
            }
        }
        let ended = program.runtime.shutdown(Duration::ZERO);
        // A worker that has ended does not run code of a user any more. The thread that tells those who
        // still wait can be in a waker, and the documentation says so.
        let is_worker = |name: &String| {
            let number = name.strip_prefix("ritsu-proto-");
            number.is_some_and(|number| number.parse::<usize>().is_ok())
        };
        let left_out = ended.is_ok() && program.gate.inside().iter().any(is_worker);
        program.gate.open();
        assert!(!left_out, "the shutdown left out a worker. {about}");
        clock.expect(format!("each result arrives after a shutdown. {about}"));
        for task in judged {
            let _ = block_on(task);
        }
    } else {
        clock.expect(format!("a task goes on while a worker is free. {about}"));
        for task in judged {
            program.runtime.block_on(task).unwrap();
        }
        program.gate.open();
        clock.expect(format!("the runtime ends. {about}"));
        drop(program.runtime);
    }
    clock.expect(format!("each result arrives and nothing is left. {about}"));
    for task in program.handles {
        task.abort();
        let _ = block_on(task);
    }
    drop((program.kept, program.peers));
    while program.alive.load(SeqCst) > 0 {
        thread::yield_now();
    }
    clock.stop();
}

/// All places but those of the known faults below.
const SOUND: [&[Place]; 4] = [&TURN, &MEMORY, &DRIVER, &LINE];

simulate!(tasks_go_on, (200, 4), CALM, |world, rng| program(
    &world, rng, &SOUND, false
));
simulate!(a_shutdown_returns, (200, 4), CALM, |world, rng| program(
    &world, rng, &SOUND, true
));
simulate_stalls!(tasks_go_on_with_stalls, (100, 4), CALM, |world, rng| {
    program(&world, rng, &SOUND, false)
});
simulate_stalls!(
    a_shutdown_returns_with_stalls,
    (100, 4),
    CALM,
    |world, rng| { program(&world, rng, &SOUND, true) }
);

// A task that woke itself in its turn is held by its worker while that looks at the driver. It has to be
// queued before the first waker is called. Seed 724 found a timer that became due between the question
// whether anything is there and the call.
simulate!(the_driver_hides_no_task, (600, 4), CALM, |world, rng| {
    program(&world, rng, &[&DRIVER], false)
});
// A write edge races removal of a socket whose read waker blocks on drop.
#[test]
fn removing_a_socket_cannot_hide_a_self_wake() {
    shuttle::check_random_with_seed(
        || {
            // Match the initial thread in ritsu_check's run_orders (seed 188, order 3).
            thread::spawn(|| ());
            program(&World::new(!188, CALM), Rng::new(188), &[&DRIVER], false);
        },
        6_454_560_888_749_213_102,
        1,
    );
}

// A producer arrives between setting the sleep bit and checking the queue.
simulate!(a_failed_park_keeps_late_work, (8, 4), CALM, |world, _| {
    let runtime = Builder::new(1).build().unwrap();
    let spawner = runtime.spawner();
    let clock = Clock::start(&world, move || spawner.state());
    let gate = runtime
        .spawner()
        .pause_once(ritsu_core_shuttle::runtime::Cut::Parking);
    let first = runtime.spawn(async {});
    gate.wait();
    let late = runtime.spawn(async { 42 });
    gate.wait();
    block_on(first).unwrap();
    assert_eq!(block_on(late).unwrap(), 42);
    clock.stop();
});

struct Forward(std::task::Waker, Gate);
impl std::task::Wake for Forward {
    fn wake(self: Arc<Self>) {
        self.0.wake_by_ref();
        self.1.pass(Stops);
    }
}

simulate!(forward_before_blocking, (12, 4), CALM, |world, _| {
    let runtime = Builder::new(2).build().unwrap();
    let spawner = runtime.spawner();
    let clock = Clock::start(&world, move || spawner.state());
    let gate = Gate::simulated();
    let stop = gate.clone();
    let (socket, peer) = world.pair(2);
    let mut io = Io::new(socket);
    let reader = runtime.spawn(async move {
        let mut first = true;
        poll_fn(|cx| {
            let wrapper = Arc::new(Forward(cx.waker().clone(), stop.clone())).into();
            let result = io.poll_io(&mut Context::from_waker(&wrapper), Side::Read, None, |s| {
                s.try_read(&mut [0])
            });
            if std::mem::take(&mut first) {
                assert!(result.is_pending());
                peer.try_write(&[1]).unwrap();
            }
            result
        })
        .await
        .unwrap()
    });
    clock.expect("the peer claims the forwarded wake before the wrapper returns");
    assert_eq!(block_on(reader).unwrap(), 1);
    while gate.inside().is_empty() {
        thread::yield_now();
    }
    gate.open();
    clock.stop();
});

#[cfg(not(feature = "wake-slot"))]
mod handoff {
    use super::*;
    use ritsu_core_shuttle::runtime::Cut;

    // One worker, fixed clock: no busy inspection or helper can take the edge.
    fn read(
        world: &World,
        runtime: &Runtime,
        nested: bool,
        polled: Arc<AtomicBool>,
    ) -> ritsu_core_shuttle::task::Handle<()> {
        let (socket, peer) = world.pair(2);
        let mut io = Io::new(socket);
        runtime.spawn(async move {
            let mut first = true;
            poll_fn(|cx| {
                let mut register = || io.poll_io(cx, Side::Read, None, |s| s.try_read(&mut [0]));
                if std::mem::take(&mut first) {
                    // Even the genuine outer waker must not opt in from block_on.
                    let result = if nested {
                        block_on(async { register() })
                    } else {
                        register()
                    };
                    assert!(result.is_pending());
                    peer.try_write(&[1]).unwrap();
                    return Poll::Pending;
                }
                assert!(!polled.swap(true, SeqCst));
                register()
            })
            .await
            .unwrap();
        })
    }

    simulate!(close_or_abort_after_selection, (8, 4), CALM, |world, _| {
        for close in [false, true] {
            let runtime = Builder::new(1).watch(None).build().unwrap();
            let gate = runtime.spawner().pause_once(Cut::Selected);
            let polled = Arc::new(AtomicBool::new(false));
            let reader = read(&world, &runtime, false, polled.clone());
            gate.wait();
            if close {
                runtime.spawner().close()
            } else {
                reader.abort()
            }
            gate.wait();
            assert!(block_on(reader).unwrap_err().is_cancelled());
            assert!(!polled.load(SeqCst));
        }
    });

    simulate!(older_work_wins_at_delivery, (8, 4), CALM, |world, _| {
        let runtime = Builder::new(1).watch(None).build().unwrap();
        let gate = runtime.spawner().pause_once(Cut::Delivering);
        let polled = Arc::new(AtomicBool::new(false));
        let reader = read(&world, &runtime, false, polled.clone());
        gate.wait();
        let earlier = runtime.spawn(async move { polled.load(SeqCst) });
        gate.wait();
        assert!(!block_on(earlier).unwrap());
        block_on(reader).unwrap();
    });

    simulate!(nested_executor_cannot_select, (8, 4), CALM, |world, _| {
        let runtime = Builder::new(1).watch(None).build().unwrap();
        // Nobody releases this gate. A misclassified wake deadlocks in Shuttle.
        let _gate = runtime.spawner().pause_once(Cut::Delivering);
        block_on(read(&world, &runtime, true, Arc::default())).unwrap();
    });
}

// The blocker has consumed its runnable. No other enqueue shortens the next scan.
simulate!(
    confirm_a_possible_stall_promptly,
    (20, 4),
    CALM,
    |world, _| {
        let runtime = Builder::new(1).build().unwrap();
        world.until_waiting(2); // worker and lookout
        let gate = Gate::simulated();
        let block = gate.clone();
        let task = runtime.spawn(async move { block.pass(Stops) });
        while gate.inside().is_empty() {
            thread::yield_now();
        }
        // Expire even the slow deadline and let the lookout sample the empty queue.
        world.advance(Duration::from_millis(4));
        world.until_expired();
        world.until_waiting(1);
        let first = world.now();
        let armed = world.advance_to_next();
        let gap = world.now() - first;
        gate.open();
        block_on(task).unwrap();
        drop(runtime);
        assert!(
            armed && gap <= Duration::from_micros(700),
            "second scan after {gap:?}"
        );
    }
);

// Delivery cannot take the lookout away from the other workers.
simulate!(
    a_waker_does_not_take_the_watch_along,
    (100, 4),
    CALM,
    |world, _| {
        let runtime = Builder::new(3).build().unwrap();
        let spawner = runtime.spawner();
        let gate = Gate::simulated();
        let waker = gate.waker(Called, Stops);
        let mut timer = Box::pin(sleep(Duration::from_millis(20)));
        runtime.block_on(poll_fn(|_| {
            let _ = timer.as_mut().poll(&mut Context::from_waker(&waker));
            Poll::Ready(())
        }));
        let clock = Clock::start(&world, move || spawner.state());
        clock.expect("a timer calls its waker");
        while gate.inside().is_empty() {
            thread::yield_now();
        }
        clock.expect("a task goes on while the watcher is in a waker");
        // One worker is in the waker, one in this turn, and the third one sleeps.
        let blocks = gate.clone();
        let (child, handle) = std::sync::mpsc::channel();
        let parent = runtime.spawn(async move {
            let behind = Spawner::current().unwrap().spawn(async {});
            child.send(behind).unwrap();
            blocks.pass(Stops);
        });
        let behind = loop {
            match handle.try_recv() {
                Ok(behind) => break behind,
                Err(_) => thread::yield_now(),
            }
        };
        block_on(behind).unwrap();
        gate.open();
        block_on(parent).unwrap();
        clock.stop();
    }
);
// A worker drops the memory of the task that ended last after it has taken the next one. Until
// 2026-12-29 a waker still lay in there if somebody joined the task just when it ended.
simulate!(
    the_memory_of_a_task_does_not_hide_the_next_one,
    (400, 20),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let runtime = Builder::new(2).build().unwrap();
        let spawner = runtime.spawner();
        let clock = Clock::start(&world, move || spawner.state());
        clock.expect("a task goes on beside a join");
        let gate = Gate::simulated();
        let others: Vec<_> = (0..2)
            .map(|_| {
                runtime.spawn(async {
                    for _ in 0..12 {
                        yield_now().await;
                    }
                })
            })
            .collect();
        let (waker, turns) = (gate.waker(Dropped, Stops), rng.below(4));
        let child = runtime.spawn(async move {
            for _ in 0..turns {
                yield_now().await;
            }
        });
        let join = runtime.spawn(async move {
            let (mut child, waker) = (child, waker);
            let _ = Pin::new(&mut child).poll(&mut Context::from_waker(&waker));
        });
        for task in others {
            runtime.block_on(task).unwrap();
        }
        gate.open();
        runtime.block_on(join).unwrap();
        clock.stop();
    }
);

// All workers are busy or have stopped, and a task lies behind each that has. The documented time
// to find those is about 2 ms for any number of workers. Some orders take 3 ms with one that has
// stopped. More stalled workers must not add a scan each.
simulate!(
    help_does_not_take_one_scan_per_stalled_worker,
    (30, 4),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let stops = 1 + rng.below(6);
        let workers = stops + 1 + rng.below(2);
        let runtime = Builder::new(workers).build().unwrap();
        let gate = Gate::simulated();
        let over = Arc::new(AtomicBool::new(false));
        let busy: Vec<_> = (0..workers)
            .map(|_| {
                let (world, over) = (world.clone(), over.clone());
                runtime.spawn(async move {
                    while !over.load(SeqCst) {
                        world.advance(Duration::from_micros(5));
                        thread::yield_now();
                        yield_now().await;
                    }
                })
            })
            .collect();
        (0..200).for_each(|_| thread::yield_now());
        let waits = Arc::new(Mutex::new(Vec::new()));
        let blocks: Vec<_> = (0..stops)
            .map(|_| {
                let (gate, waits, world) = (gate.clone(), waits.clone(), world.clone());
                runtime.spawn(async move {
                    let queued = world.now();
                    let behind = async move {
                        let waited = world.now() - queued;
                        waits.lock().unwrap().push(waited);
                    };
                    Spawner::current().unwrap().spawn(behind).detach();
                    gate.pass(Stops);
                })
            })
            .collect();
        while waits.lock().unwrap().len() < stops {
            thread::yield_now();
        }
        over.store(true, SeqCst);
        gate.open();
        // A failure while the workers run would end the process.
        drop((busy, blocks, runtime));
        let worst = *waits.lock().unwrap().iter().max().unwrap();
        assert!(
            worst <= Duration::from_millis(5),
            "a task waited {worst:?} behind {stops} of {workers} workers that had stopped"
        );
    }
);
