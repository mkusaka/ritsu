//! The whole scheduler and driver in a simulated world. Shuttle chooses every switch
//! between threads from a seed, so a failure can be repeated. Lost-wake cases disable both
//! kinds of watcher; help cases use the default watch and the selected build's watcher.
#![cfg(not(miri))]
use ritsu_check::{
    sim::{Faults, Queue, Socket, World},
    simulate, simulate_stalls, Rng,
};
use ritsu_core_shuttle::{
    local::spawn_local,
    runtime::{block_on, Builder, Runtime, Spawner, Spread},
    source::{sleep, Io, PollState, Side},
    task::{Handle, JoinError},
};
use shuttle::{sync::Mutex, thread};
use std::{
    future::{poll_fn, Future},
    io,
    // Shuttle does not switch here, and Waker needs this Arc.
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    task::{Poll, Wake, Waker},
    time::Duration,
};

const CALM: Faults = Faults {
    late: 0,
    repeated: 0,
    lost: 0,
    spurious: 0,
    short: 0,
};
/// What a kernel may do.
const NOISY: Faults = Faults {
    late: 20,
    repeated: 20,
    spurious: 20,
    ..CALM
};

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

/// Everybody waits until it is open.
struct Gate(Mutex<(bool, Vec<Waker>)>);
impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new((false, Vec::new()))))
    }
    fn open(&self) {
        let wakers = {
            let mut state = self.0.lock().unwrap();
            state.0 = true;
            std::mem::take(&mut state.1)
        };
        wakers.into_iter().for_each(Waker::wake);
    }
    async fn passed(&self) {
        poll_fn(|context| {
            let mut state = self.0.lock().unwrap();
            if state.0 {
                return Poll::Ready(());
            }
            state.1.push(context.waker().clone());
            Poll::Pending
        })
        .await
    }
}

/// Start a task that does its work itself, or in a local task of its worker.
fn start<F>(runtime: &Runtime, local: bool, work: F) -> Handle<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    runtime.spawn(async move {
        if !local {
            return work.await;
        }
        let gate = Gate::new();
        let open = gate.clone();
        spawn_local(async move {
            work.await;
            open.open();
        })
        .detach();
        gate.passed().await
    })
}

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

// A tree of tasks that spawn, yield, wait for each other, cancel and detach. Every one
// has to end, and every future has to be destroyed.
//
// With `block`, some turns wait inside a poll for a task that they have just queued. At
// least one worker stays free of that. So everything ends only if no task waits forever
// while a worker is idle.
fn tree(world: &World, mut rng: Rng, block: bool) {
    let workers = 1 + usize::from(block) + rng.below(3);
    let builder = Builder::new(workers);
    let runtime = if block { builder } else { builder.watch(None) };
    let runtime = runtime.build().unwrap();
    let clock = block.then(|| Clock::start(world, runtime.spawner()));
    let blocked = Arc::new(AtomicUsize::new(if block { 0 } else { workers }));
    let alive = Arc::new(AtomicUsize::new(0));
    let count = 1 + rng.below(4);
    let mut roots = Vec::new();
    let mut gates = Vec::new();
    for _ in 0..count {
        let gate = Gate::new();
        gates.push(gate.clone());
        let (steps, seed) = (rng.below(4), rng.below(1 << 20) as u64);
        let guard = Alive::new(&alive);
        let (alive, blocked) = (alive.clone(), blocked.clone());
        roots.push(runtime.spawn(async move {
            let _guard = guard;
            let mut rng = Rng::new(seed);
            let mut children: Vec<Handle<usize>> = Vec::new();
            for _ in 0..steps {
                match rng.below(if block { 7 } else { 5 }) {
                    0 => yield_now().await,
                    1 => gate.passed().await,
                    2 => drop(children.pop()),
                    5 | 6 => {
                        if blocked.fetch_add(1, SeqCst) + 1 < workers {
                            let gate = Arc::new((Mutex::new(false), shuttle::sync::Condvar::new()));
                            let open = gate.clone();
                            let child = Spawner::current().unwrap().spawn(async move {
                                *open.0.lock().unwrap() = true;
                                open.1.notify_all();
                            });
                            block_until(&gate);
                            child.await.unwrap();
                        }
                        blocked.fetch_sub(1, SeqCst);
                    }
                    3 => {
                        if let Some(child) = children.pop() {
                            assert_eq!(child.await.unwrap(), 7);
                        }
                    }
                    _ => {
                        let guard = Alive::new(&alive);
                        let gate = gate.clone();
                        let turns = rng.below(3);
                        children.push(Spawner::current().unwrap().spawn(async move {
                            let _guard = guard;
                            for _ in 0..turns {
                                yield_now().await;
                            }
                            gate.passed().await;
                            7
                        }));
                    }
                }
            }
            for child in children {
                assert_eq!(child.await.unwrap(), 7);
            }
        }));
    }
    let opener = thread::spawn(move || gates.iter().for_each(|gate| gate.open()));
    block_on(async {
        for root in roots {
            root.await.unwrap();
        }
    });
    opener.join().unwrap();
    drop(runtime);
    if let Some(clock) = clock {
        clock.stop();
    }
    assert_eq!(alive.load(SeqCst), 0);
}

simulate!(every_task_of_a_tree_ends, (150, 25), CALM, |world, rng| {
    tree(&world, rng, false)
});

simulate!(
    no_task_waits_forever_while_a_worker_is_idle,
    (100, 15),
    CALM,
    |world, rng| tree(&world, rng, true)
);

// Wakes, spawns and cancellations from outside while the workers end.
fn closing(mut rng: Rng) {
    let runtime = Builder::new(1 + rng.below(3)).watch(None).build().unwrap();
    let alive = Arc::new(AtomicUsize::new(0));
    let spawner = runtime.spawner();
    let gates: Vec<_> = (0..3).map(|_| Gate::new()).collect();
    let mut tasks = Vec::new();
    for gate in &gates {
        let (guard, gate) = (Alive::new(&alive), gate.clone());
        let turns = rng.below(3);
        tasks.push(runtime.spawn(async move {
            let _guard = guard;
            for _ in 0..turns {
                yield_now().await;
            }
            gate.passed().await;
        }));
    }
    let late = Alive::new(&alive);
    let other = thread::spawn(move || {
        gates.iter().for_each(|gate| gate.open());
        spawner.spawn(async move {
            let _late = late;
            std::future::pending::<()>().await
        })
    });
    drop(runtime);
    let late = other.join().unwrap();
    let late = block_on(late).unwrap_err();
    assert!(matches!(late, JoinError::Cancelled | JoinError::Closed));
    for task in tasks {
        // It ended or it was cancelled. Both have to be reported.
        let _ = block_on(task);
    }
    assert_eq!(alive.load(SeqCst), 0);
}

simulate!(
    nothing_is_left_when_the_workers_end,
    (150, 25),
    CALM,
    |_, rng| closing(rng)
);

// A task that wakes itself in its turn is in the hand of its worker afterwards. If that one then
// calls a waker that blocks until the task has run again, the other worker has to run it.
simulate!(
    a_task_that_goes_on_is_not_behind_a_blocked_waker,
    (300, 15),
    CALM,
    |world, rng| {
        type Turns = (Mutex<usize>, shuttle::sync::Condvar);
        struct Blocks(Arc<Turns>, Arc<Gate>);
        impl Wake for Blocks {
            fn wake(self: Arc<Self>) {
                let (turns, more) = &*self.0;
                let mut now = turns.lock().unwrap();
                // One turn may have begun already.
                let enough = *now + 2;
                while *now < enough {
                    now = more.wait(now).unwrap();
                }
                drop(now);
                self.1.open();
            }
        }
        let mut rng = rng;
        let runtime = Builder::new(2 + rng.below(2)).build().unwrap();
        let clock = Clock::start(&world, runtime.spawner());
        let turns = Arc::new((Mutex::new(0), shuttle::sync::Condvar::new()));
        let done = Arc::new(AtomicBool::new(false));
        let (ends, counted) = (done.clone(), turns.clone());
        let task = runtime.spawn(async move {
            while !ends.load(SeqCst) {
                *counted.0.lock().unwrap() += 1;
                counted.1.notify_all();
                // Half of the seeds prefer one thread until it yields.
                thread::yield_now();
                yield_now().await;
            }
        });
        let passed = Gate::new();
        let mut timer = Box::pin(sleep(Duration::from_millis(1)));
        let waker = Waker::from(Arc::new(Blocks(turns, passed.clone())));
        let waits = runtime.block_on(poll_fn(|_| {
            let mut context = std::task::Context::from_waker(&waker);
            Poll::Ready(timer.as_mut().poll(&mut context).is_pending())
        }));
        // The clock may have passed the time before the first poll.
        if waits {
            block_on(passed.passed());
        }
        done.store(true, SeqCst);
        block_on(task).unwrap();
        clock.stop();
    }
);

// One worker delivers timers of several tasks and gives some to another one, which may have
// ended by then and refuse them. Tasks that yield keep both awake, or nothing would be given.
simulate!(
    a_batch_meets_a_worker_that_has_ended,
    (300, 15),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let workers = 2 + rng.below(2);
        let spread = [Spread::Surplus, Spread::Shortest, Spread::Home][rng.below(3)];
        let builder = Builder::new(workers).spread(spread).watch(None);
        let runtime = builder.build().unwrap();
        let alive = Arc::new(AtomicUsize::new(0));
        for _ in 0..4 {
            let guard = Alive::new(&alive);
            let task = runtime.spawn(async move {
                let _guard = guard;
                sleep(Duration::from_secs(1)).await;
                yield_now().await;
            });
            task.detach();
        }
        for _ in 0..workers {
            let guard = Alive::new(&alive);
            let task = runtime.spawn(async move {
                let _guard = guard;
                for _ in 0..200 {
                    // Half of the seeds prefer one thread until it yields.
                    thread::yield_now();
                    yield_now().await;
                }
            });
            task.detach();
        }
        (0..rng.below(60)).for_each(|_| thread::yield_now());
        world.advance(Duration::from_secs(1));
        (0..rng.below(20)).for_each(|_| thread::yield_now());
        drop(runtime);
        assert_eq!(alive.load(SeqCst), 0);
    }
);

// Local tasks wake each other on their worker and are woken from outside. Movable tasks of
// the same worker run in between. At the end some still wait and are destroyed.
fn local(mut rng: Rng) {
    let runtime = Builder::new(1 + rng.below(3)).watch(None).build().unwrap();
    let alive = Arc::new(AtomicUsize::new(0));
    let ended = Arc::new(AtomicUsize::new(0));
    let gates: Vec<_> = (0..2).map(|_| Gate::new()).collect();
    let (count, turns) = (1 + rng.below(3), rng.below(3));
    let wait = rng.below(2) == 0;
    let parents: Vec<_> = gates
        .iter()
        .map(|gate| {
            let (gate, alive, ended) = (gate.clone(), alive.clone(), ended.clone());
            runtime.spawn(async move {
                let mut others = Vec::new();
                for _ in 0..count {
                    let guard = Alive::new(&alive);
                    let (gate, ended) = (gate.clone(), ended.clone());
                    spawn_local(async move {
                        let _guard = (guard, std::rc::Rc::new(()));
                        let child = spawn_local(async move {
                            for _ in 0..turns {
                                yield_now().await;
                            }
                            gate.passed().await;
                            std::rc::Rc::new(7)
                        });
                        match child.await {
                            Ok(value) => assert_eq!(*value, 7),
                            Err(error) => assert!(!wait, "{error:?}"),
                        }
                        ended.fetch_add(1, SeqCst);
                    })
                    .detach();
                    let guard = Alive::new(&alive);
                    spawn_local(async move {
                        let _guard = guard;
                        std::future::pending::<()>().await
                    })
                    .detach();
                    others.push(Spawner::current().unwrap().spawn(yield_now()));
                }
                for other in others {
                    // Cancelled if the runtime ends before this task.
                    assert!(other.await.is_ok() || !wait);
                }
            })
        })
        .collect();
    let opener = thread::spawn(move || gates.iter().for_each(|gate| gate.open()));
    if wait {
        for parent in parents {
            block_on(parent).unwrap();
        }
        while ended.load(SeqCst) < 2 * count {
            thread::yield_now();
        }
        drop(runtime);
    } else {
        // The end races with the first polls and with the wakes.
        drop(runtime);
        drop(parents);
    }
    opener.join().unwrap();
    assert_eq!(alive.load(SeqCst), 0);
}

simulate!(
    local_tasks_run_and_none_is_left,
    (300, 25),
    CALM,
    |_, rng| local(rng)
);

async fn read(socket: &mut Io<Socket>, buffer: &mut [u8], shortcut: bool) -> io::Result<usize> {
    if !shortcut {
        return socket.read_with(|socket| socket.try_read(buffer)).await;
    }
    let asked = Some(buffer.len());
    poll_fn(|context| socket.poll_io(context, Side::Read, asked, |socket| socket.try_read(buffer)))
        .await
}

async fn write_all(socket: &mut Io<Socket>, mut bytes: &[u8], shortcut: bool) -> io::Result<()> {
    while !bytes.is_empty() {
        let count = if shortcut {
            let asked = Some(bytes.len());
            poll_fn(|context| {
                socket.poll_io(context, Side::Write, asked, |socket| {
                    socket.try_write(bytes)
                })
            })
            .await?
        } else {
            socket.write_with(|socket| socket.try_write(bytes)).await?
        };
        bytes = &bytes[count..];
    }
    Ok(())
}

// Each connection is a task. The clients are threads that send some bytes, read them
// back and close. Every byte has to come back, and every task has to see the end.
fn echo(world: &World, mut rng: Rng, shortcut: bool, local: bool) {
    let workers = 1 + rng.below(2);
    let runtime = Builder::new(workers).watch(None).build().unwrap();
    let mut tasks = Vec::new();
    let mut clients = Vec::new();
    for _ in 0..1 + rng.below(2) {
        let (server, client) = world.pair(1 + rng.below(4));
        let size = 1 + rng.below(4);
        tasks.push(start(&runtime, local, async move {
            let mut server = Io::new(server);
            let mut buffer = vec![0; size];
            loop {
                let count = read(&mut server, &mut buffer, shortcut).await.unwrap();
                if count == 0 {
                    return;
                }
                // The client can be gone already.
                let _ = write_all(&mut server, &buffer[..count], shortcut).await;
            }
        }));
        let hasty = rng.chance(25);
        clients.push(thread::spawn(move || {
            let queue = Queue::new();
            queue.add(&client, 0);
            let (mut sent, mut back) = (0, Vec::<u8>::new());
            const TEXT: [u8; 5] = [1, 2, 3, 4, 5];
            while back.len() < TEXT.len() {
                let wrote = client.try_write(&TEXT[sent..]);
                sent += wrote.as_ref().map_or(0, |count| *count);
                if hasty && sent > 2 {
                    // Data and the end arrive together.
                    return;
                }
                let mut buffer = [0; 2];
                let read = client.try_read(&mut buffer);
                back.extend(&buffer[..read.as_ref().map_or(0, |count| *count)]);
                if (wrote.is_err() || sent == TEXT.len()) && read.is_err() {
                    queue.wait(&mut Vec::new(), None);
                }
            }
            assert_eq!(back, TEXT);
        }));
    }
    for client in clients {
        client.join().unwrap();
    }
    block_on(async {
        for task in tasks {
            task.await.unwrap();
        }
    });
    drop(runtime);
}

simulate!(
    sockets_echo_with_the_shortcut,
    (150, 15),
    NOISY,
    |world, rng| echo(&world, rng, true, false)
);

simulate!(
    sockets_echo_without_the_shortcut,
    (100, 15),
    Faults { short: 30, ..NOISY },
    |world, rng| echo(&world, rng, false, false)
);

simulate!(
    sockets_of_local_tasks_echo,
    (150, 15),
    NOISY,
    |world, rng| echo(&world, rng, true, true)
);

// Sleeps of tasks and of a thread outside. The clock moves only when somebody waits.
fn timers(world: &World, mut rng: Rng, local: bool) {
    let mut builder = Builder::new(1 + rng.below(2));
    // With a watcher, a wake during the sleep has to end the sleep by itself.
    if !local || rng.below(2) == 0 {
        builder = builder.watch(None);
    }
    let runtime = builder.build().unwrap();
    let begin = world.now();
    let mut tasks: Vec<Handle<()>> = Vec::new();
    for _ in 0..1 + rng.below(3) {
        let waits: Vec<_> = (0..1 + rng.below(2))
            .map(|_| 1 + rng.below(3) as u64)
            .collect();
        let world = world.clone();
        tasks.push(start(&runtime, local, async move {
            for seconds in waits {
                let due = world.now() + Duration::from_secs(seconds);
                let wrong = Box::pin(sleep(Duration::from_secs(100)));
                let mut both = (Box::pin(sleep(Duration::from_secs(seconds))), wrong);
                poll_fn(|context| {
                    let _ = both.1.as_mut().poll(context);
                    both.0.as_mut().poll(context)
                })
                .await;
                assert!(world.now() >= due);
            }
        }));
    }
    let clock = Clock::start(world, runtime.spawner());
    runtime.block_on(async {
        sleep(Duration::from_secs(1)).await;
        for task in tasks {
            task.await.unwrap();
        }
    });
    clock.stop();
    assert!(world.now() >= begin + Duration::from_secs(1));
    drop(runtime);
}

simulate!(
    timers_fire_after_their_time,
    (150, 15),
    CALM,
    |world, rng| timers(&world, rng, false)
);

// The clock moves while a timer is added and a worker goes to sleep, once for each timer.
// Nothing else ends a sleep for good, so a lost alarm is a deadlock. In some orders the time
// has passed before the alarm is set.
simulate!(
    an_earlier_timer_is_noticed_by_whoever_waits,
    (100, 15),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let runtime = Builder::new(1 + rng.below(2)).watch(None).build().unwrap();
        let runtime = Arc::new(runtime);
        // Whoever goes to sleep sets the alarm for this one, if there is no earlier one.
        let later = (rng.below(4) != 0).then(|| runtime.spawn(sleep(Duration::from_secs(50))));
        for _ in 0..3 {
            let earlier = sleep(Duration::from_secs(1));
            let outside = rng.below(2) == 0;
            let here = runtime.clone();
            let waiting = thread::spawn(move || {
                if outside {
                    here.block_on(earlier);
                } else {
                    here.block_on(here.spawn(earlier)).unwrap();
                }
            });
            // Ends sleeps, so that another one begins.
            let (here, wakes) = (runtime.clone(), rng.below(4));
            let waking = thread::spawn(move || {
                (0..wakes).for_each(|_| here.spawn(async {}).detach());
            });
            (0..rng.below(20)).for_each(|_| thread::yield_now());
            world.advance(Duration::from_secs(1));
            waiting.join().unwrap();
            waking.join().unwrap();
        }
        drop(later);
        drop(runtime);
    }
);

simulate!(timers_of_local_tasks_fire, (150, 15), CALM, |world, rng| {
    timers(&world, rng, true)
});

fn block_until(gate: &(Mutex<bool>, shuttle::sync::Condvar)) {
    let mut open = gate.0.lock().unwrap();
    while !*open {
        open = gate.1.wait(open).unwrap();
    }
}

/// Move the clock whenever somebody waits for it, until the guard is dropped.
struct Clock(Arc<AtomicBool>, Option<thread::JoinHandle<()>>);
impl Clock {
    fn start(world: &World, spawner: Spawner) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let (stop, world) = (done.clone(), world.clone());
        let thread = thread::spawn(move || {
            for step in 0.. {
                if stop.load(SeqCst) {
                    return;
                }
                assert!(step < 20_000, "stuck: {}", spawner.state());
                world.advance_to_next();
                thread::yield_now();
            }
        });
        Self(done, Some(thread))
    }
    fn stop(mut self) {
        self.0.store(true, SeqCst);
        self.1.take().unwrap().join().unwrap();
    }
}

// Whoever slept first watched the others. If just this worker got the long turn, nobody
// watched any more. All sleep for a while first, so that every role is taken.
simulate!(
    a_task_queued_during_a_long_turn_is_rescued,
    (50, 15),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let runtime = Builder::new(2 + rng.below(2)).build().unwrap();
        let clock = Clock::start(&world, runtime.spawner());
        for _ in 0..1 + rng.below(2) {
            // From nothing to several periods of the watcher.
            for _ in 0..rng.below(4) {
                world.advance(Duration::from_millis(6));
                (0..20).for_each(|_| thread::yield_now());
            }
            let gate = Arc::new((Mutex::new(false), shuttle::sync::Condvar::new()));
            let parent = runtime.spawn(async move {
                let open = gate.clone();
                // The only task in the queue, so nobody is called for it.
                let child = Spawner::current().unwrap().spawn(async move {
                    *open.0.lock().unwrap() = true;
                    open.1.notify_all();
                });
                block_until(&gate);
                child.await.unwrap();
            });
            block_on(parent).unwrap();
        }
        clock.stop();
    }
);

type Door = Arc<(Mutex<bool>, shuttle::sync::Condvar)>;

fn door(open: bool) -> Door {
    Arc::new((Mutex::new(open), shuttle::sync::Condvar::new()))
}

fn open(door: &Door) {
    *door.0.lock().unwrap() = true;
    door.1.notify_all();
}

/// Block one worker with a lone task behind it and run `turn` on a pinned task on the other.
/// Pass `true` while the lone task is waiting to run. The test can also release the parent to
/// shut down cleanly if help fails.
fn lone_task(
    runtime: &Runtime,
    mut turn: impl FnMut(&mut std::task::Context<'_>, bool) -> Poll<()> + Send + 'static,
) -> (Handle<()>, Arc<AtomicBool>, Door, Arc<AtomicBool>) {
    let waits = Arc::new(AtomicBool::new(false));
    let (blocked, go, ran) = (door(false), door(false), Arc::new(AtomicBool::new(false)));
    let done = door(false);
    let (inside, begin, flag, there) = (blocked.clone(), go.clone(), ran.clone(), waits.clone());
    let (finished, release) = (ran.clone(), done.clone());
    let parent = runtime.spawn(async move {
        open(&inside);
        block_until(&begin);
        let end = release.clone();
        let child = async move {
            flag.store(true, SeqCst);
            open(&end);
        };
        Spawner::current().unwrap().spawn(child).detach();
        there.store(true, SeqCst);
        block_until(&release);
    });
    block_until(&blocked);
    // One worker is in its turn, so this runs on the other one.
    let ready = waits.clone();
    let turns = poll_fn(move |context| turn(context, ready.load(SeqCst) && !finished.load(SeqCst)));
    let start = runtime.spawn(async move { spawn_local(turns).detach() });
    block_on(start).unwrap();
    open(&go);
    (parent, ran, done, waits)
}

// No worker sleeps, so no lookout and no watcher helps. The busy worker has to look by itself.
simulate!(
    a_worker_that_is_always_busy_helps_a_blocked_one,
    (20, 10),
    CALM,
    |world, _| {
        let runtime = Builder::new(2).build().unwrap();
        // Two looks, each 1 ms and up to 32 turns after the last one, and some turns for the rest.
        let mut turns = 0;
        let (parent, ran, _, _) = lone_task(&runtime, move |context, waits| {
            turns += usize::from(waits);
            assert!(turns <= 2 * (10 + 32) + 4, "busy turns and no help");
            world.advance(Duration::from_micros(100));
            context.waker().wake_by_ref();
            thread::yield_now();
            Poll::Pending
        });
        block_on(parent).unwrap();
        assert!(ran.load(SeqCst));
    }
);

// Pass the deadline of the worker's next look while it is in a turn, then let it nap.
// Time advances only with both workers awake. The lookout may sample later if it is delayed.
simulate!(
    a_worker_that_naps_between_two_samples_helps_a_blocked_one,
    (20, 10),
    CALM,
    |world, _| {
        let runtime = Builder::new(2).build().unwrap();
        let spawner = runtime.spawner();
        // Closed: the turn waits. The waker is there once the task has seen the door open.
        let gate = door(true);
        let (closed, waker) = (gate.clone(), Arc::new(Mutex::new(None::<Waker>)));
        let (inside, own) = (Arc::new(AtomicUsize::new(0)), waker.clone());
        let turns = inside.clone();
        let (parent, ran, release, published) = lone_task(&runtime, move |context, _| {
            turns.fetch_add(1, SeqCst);
            block_until(&closed);
            *own.lock().unwrap() = Some(context.waker().clone());
            Poll::Pending
        });
        // Do not count naps while the stalled parent has yet to publish its child.
        while !published.load(SeqCst) {
            thread::yield_now();
        }
        // Two turns for each nap, so the clock is read at most once for its 32nd turn.
        for _ in 0..10 {
            while !ran.load(SeqCst) && spawner.state().starts_with("asleep 0 ") {
                thread::yield_now();
            }
            if ran.load(SeqCst) {
                break;
            }
            *gate.0.lock().unwrap() = false;
            let before = inside.load(SeqCst);
            waker.lock().unwrap().take().unwrap().wake();
            while inside.load(SeqCst) == before {
                thread::yield_now();
            }
            world.advance(Duration::from_millis(11));
            world.until_expired();
            open(&gate);
        }
        // The last nap ends when the task is there.
        (0..200).for_each(|_| thread::yield_now());
        let helped = ran.load(SeqCst);
        let state = (!helped).then(|| spawner.state());
        open(&release);
        block_on(parent).unwrap();
        drop(runtime);
        assert!(helped, "ten naps and no help: {}", state.unwrap());
    }
);

// Two long turns offer work at the same time. The second one calls nobody while the worker that
// was called for the first still searches. That one can find a third long turn, and then only the
// watcher is left to look at the second queue.
simulate!(
    an_offer_during_a_search_is_not_forgotten,
    (100, 15),
    CALM,
    |world, _| {
        let runtime = Builder::new(4).build().unwrap();
        let clock = Clock::start(&world, runtime.spawner());
        let gate = Arc::new((Mutex::new(false), shuttle::sync::Condvar::new()));
        let parents = [false, true].map(|opens| {
            let gate = gate.clone();
            runtime.spawn(async move {
                let here = Spawner::current().unwrap();
                let children = [true, false].map(|first| {
                    let gate = gate.clone();
                    here.spawn(async move {
                        if opens {
                            *gate.0.lock().unwrap() = true;
                            gate.1.notify_all();
                        } else if first {
                            block_until(&gate);
                        }
                    })
                });
                block_until(&gate);
                for child in children {
                    child.await.unwrap();
                }
            })
        });
        block_on(async {
            for parent in parents {
                parent.await.unwrap();
            }
        });
        clock.stop();
    }
);

// One worker is blocked by a task that waits for a thing that only a socket of the same
// worker brings. A sleeper has to look after it.
simulate!(
    a_socket_of_a_blocked_worker_is_served,
    (20, 10),
    CALM,
    |world, _| {
        let runtime = Builder::new(2).build().unwrap();
        let (server, client) = world.pair(4);
        let gate = Arc::new((Mutex::new(false), shuttle::sync::Condvar::new()));
        let open = gate.clone();
        let reading = Arc::new(AtomicBool::new(false));
        let ready = reading.clone();
        let done = Arc::new(AtomicBool::new(false));
        let parent = runtime.spawn(async move {
            let reader = Spawner::current().unwrap().spawn(async move {
                let mut server = Io::new(server);
                ready.store(true, SeqCst);
                read(&mut server, &mut [0; 4], true).await.unwrap();
                *open.0.lock().unwrap() = true;
                open.1.notify_all();
            });
            // Now the source belongs to this worker, or to another one that took the task.
            while !reading.load(SeqCst) {
                // Half of the seeds prefer one thread until it yields.
                thread::yield_now();
                yield_now().await;
            }
            client.try_write(&[1]).unwrap();
            block_until(&gate);
            reader.await.unwrap();
        });
        let clock = thread::spawn({
            let done = done.clone();
            move || {
                while !done.load(SeqCst) {
                    world.advance_to_next();
                    thread::yield_now();
                }
            }
        });
        // Keeps the other worker in its queue, whose waits can end by a deadline.
        let idle = runtime.spawn(async {
            loop {
                sleep(Duration::from_secs(3600)).await;
            }
        });
        block_on(parent).unwrap();
        drop(idle);
        done.store(true, SeqCst);
        clock.join().unwrap();
    }
);

// A state can outlive its source. Race both edges with extraction, shutdown
// and cancellation, then require a fresh registration to make progress.
simulate!(
    poll_state_outlives_the_driver,
    (60, 10),
    NOISY,
    |world, mut_rng| {
        let mut rng = mut_rng;
        let first = Builder::new(1).watch(None).build().unwrap();
        let (socket, peer) = world.pair(1);
        socket.try_write(b"a").unwrap();
        let socket = Io::new(socket);
        let (socket, old) = block_on(first.spawn(async move {
            let mut old = PollState::new();
            poll_fn(|cx| {
                assert!(socket
                    .poll_read_with(&mut old, cx, |s| s.try_read(&mut [0]))
                    .is_pending());
                assert!(socket
                    .poll_write_with(&mut old, cx, |s| s.try_write(b"b"))
                    .is_pending());
                Poll::Ready(())
            })
            .await;
            (socket, old)
        }))
        .unwrap();
        let edge = thread::spawn(move || {
            assert_eq!(peer.try_read(&mut [0]).unwrap(), 1);
            peer.try_write(b"c").unwrap();
            peer
        });
        let close = thread::spawn(move || first.shutdown_background());
        let socket = if rng.below(2) == 0 {
            Io::new(socket.into_inner().unwrap())
        } else {
            socket
        };
        close.join().unwrap();
        let cancel = thread::spawn(move || drop(old));
        let next = Builder::new(1).watch(None).build().unwrap();
        block_on(next.spawn(async move {
            let mut state = PollState::new();
            let mut byte = [0];
            assert_eq!(
                poll_fn(|cx| socket.poll_read_with(&mut state, cx, |s| s.try_read(&mut byte)))
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(byte, *b"c");
            assert_eq!(
                poll_fn(|cx| socket.poll_write_with(&mut state, cx, |s| s.try_write(b"d")))
                    .await
                    .unwrap(),
                1
            );
        }))
        .unwrap();
        let peer = edge.join().unwrap();
        let mut byte = [0];
        assert_eq!(peer.try_read(&mut byte).unwrap(), 1);
        assert_eq!(byte, *b"d");
        cancel.join().unwrap();
    }
);

// A thread that is no worker uses a socket. Its events come through the queue of a worker
// that may sleep elsewhere.
simulate!(
    a_thread_outside_uses_a_socket,
    (100, 15),
    NOISY,
    |world, rng| {
        let mut rng = rng;
        let runtime = Builder::new(1 + rng.below(2)).watch(None).build().unwrap();
        let (server, client) = world.pair(2);
        let task = runtime.spawn(async move {
            let mut server = Io::new(server);
            let mut buffer = [0; 3];
            while let Ok(count @ 1..) = read(&mut server, &mut buffer, true).await {
                write_all(&mut server, &buffer[..count], true)
                    .await
                    .unwrap();
            }
        });
        runtime.block_on(async {
            let mut client = Io::new(client);
            for value in 0..3 {
                write_all(&mut client, &[value], true).await.unwrap();
                let mut buffer = [9; 2];
                assert_eq!(read(&mut client, &mut buffer, true).await.unwrap(), 1);
                assert_eq!(buffer[0], value);
            }
        });
        block_on(task).unwrap();
    }
);

// The same after a rest. With the first protocol driver A hung here at seed 3, because the
// watcher had left. Driver B did not, because it gives its role on.
simulate!(
    a_socket_of_a_blocked_worker_after_a_rest,
    (60, 15),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let runtime = Builder::new(2).build().unwrap();
        let (server, client) = world.pair(4);
        let clock = Clock::start(&world, runtime.spawner());
        let gate = Arc::new((Mutex::new(false), shuttle::sync::Condvar::new()));
        let open = gate.clone();
        let reader = runtime.spawn(async move {
            let mut server = Io::new(server);
            read(&mut server, &mut [0; 4], true).await.unwrap();
            *open.0.lock().unwrap() = true;
            open.1.notify_all();
        });
        for _ in 0..rng.below(4) {
            world.advance(Duration::from_millis(6));
            (0..20).for_each(|_| thread::yield_now());
        }
        let blocker = runtime.spawn(async move {
            client.try_write(&[1]).unwrap();
            block_until(&gate);
        });
        block_on(blocker).unwrap();
        block_on(reader).unwrap();
        clock.stop();
    }
);

// Several workers get a long turn one after the other. Each may be the one that was woken
// to watch. With the second protocol only the watcher handed its duty on, and a sleeper
// that had just been woken for it did not.
simulate!(
    long_turns_in_a_row_leave_somebody_to_help,
    (150, 20),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let workers = 3 + rng.below(2);
        let runtime = Builder::new(workers).build().unwrap();
        let clock = Clock::start(&world, runtime.spawner());
        for _ in 0..rng.below(4) {
            world.advance(Duration::from_millis(2));
            (0..20).for_each(|_| thread::yield_now());
        }
        // All but one worker block until the last task has run.
        let gate = Arc::new((Mutex::new(false), shuttle::sync::Condvar::new()));
        let blocked = Arc::new(AtomicUsize::new(0));
        let blockers: Vec<_> = (1..workers)
            .map(|_| {
                let (gate, blocked) = (gate.clone(), blocked.clone());
                runtime.spawn(async move {
                    if blocked.fetch_add(1, SeqCst) + 2 == workers {
                        // The last one. Its child is the only task that is left.
                        let open = gate.clone();
                        let child = async move {
                            *open.0.lock().unwrap() = true;
                            open.1.notify_all();
                        };
                        Spawner::current().unwrap().spawn(child).detach();
                    }
                    block_until(&gate);
                })
            })
            .collect();
        for blocker in blockers {
            block_on(blocker).unwrap();
        }
        clock.stop();
    }
);

// A sleeper that was called may have woken up by itself meanwhile and sleep again. It must not
// count as searching then, or nobody is called any more. All rest at the end, so a new timer
// from outside is noticed only through a call.
simulate_stalls!(
    a_call_that_comes_late_does_not_mute_the_next_one,
    (60, 15),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let runtime = Arc::new(Builder::new(3).build().unwrap());
        let clock = Clock::start(&world, runtime.spawner());
        let callers: Vec<_> = (0..2)
            .map(|_| {
                let (here, pause) = (runtime.clone(), rng.below(30));
                thread::spawn(move || {
                    for _ in 0..3 {
                        (0..pause).for_each(|_| thread::yield_now());
                        here.block_on(sleep(Duration::from_micros(500)));
                    }
                })
            })
            .collect();
        callers
            .into_iter()
            .for_each(|caller| caller.join().unwrap());
        // Long enough that all rest.
        for _ in 0..4 {
            world.advance(Duration::from_millis(2));
            (0..20).for_each(|_| thread::yield_now());
        }
        runtime.block_on(sleep(Duration::from_millis(1)));
        clock.stop();
    }
);

// The same programs, with one thread at a time held up for long.
simulate_stalls!(a_tree_ends_with_stalls, (100, 10), CALM, |world, rng| tree(
    &world, rng, false
));
simulate_stalls!(
    a_tree_with_blocking_tasks_ends_with_stalls,
    (100, 10),
    CALM,
    |world, rng| tree(&world, rng, true)
);
simulate_stalls!(nothing_is_left_with_stalls, (150, 10), CALM, |_, rng| {
    closing(rng)
});
simulate_stalls!(
    local_tasks_end_with_stalls,
    (150, 10),
    CALM,
    |_, rng| local(rng)
);
simulate_stalls!(sockets_echo_with_stalls, (150, 10), NOISY, |world, rng| {
    let mut rng = rng;
    let inside = rng.below(2) == 0;
    echo(&world, rng, true, inside)
});
simulate_stalls!(timers_fire_with_stalls, (100, 10), CALM, |world, rng| {
    let mut rng = rng;
    let inside = rng.below(2) == 0;
    timers(&world, rng, inside)
});

// Sources and timers come and go while the workers park, so the number of them passes through
// zero. A thread outside adds one while whoever waits for events may be about to stop. All
// workers may sleep, and then only that thread can tell one of them. Tasks from other threads
// call sleepers at the same time.
simulate_stalls!(
    sources_and_timers_come_and_go_while_workers_park,
    (40, 15),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let runtime = Arc::new(Builder::new(1 + rng.below(3)).build().unwrap());
        let clock = Clock::start(&world, runtime.spawner());
        let mut threads = Vec::new();
        for _ in 0..1 + rng.below(2) {
            let (here, world) = (runtime.clone(), world.clone());
            let steps: Vec<_> = (0..3).map(|_| (rng.below(2), rng.below(12))).collect();
            threads.push(thread::spawn(move || {
                for (kind, pause) in steps {
                    (0..pause).for_each(|_| thread::yield_now());
                    if kind == 0 {
                        here.block_on(sleep(Duration::from_millis(1)));
                        continue;
                    }
                    let (server, client) = world.pair(1);
                    let writer = thread::spawn(move || client.try_write(&[1]).unwrap());
                    here.block_on(async {
                        let mut server = Io::new(server);
                        read(&mut server, &mut [0], true).await.unwrap();
                    });
                    writer.join().unwrap();
                }
            }));
        }
        for _ in 0..rng.below(3) {
            let (here, tasks) = (runtime.clone(), 1 + rng.below(4));
            threads.push(thread::spawn(move || {
                (0..tasks).for_each(|_| here.spawn(yield_now()).detach());
            }));
        }
        for thread in threads {
            thread.join().unwrap();
        }
        clock.stop();
    }
);

// The last timer ends while another thread adds one. That thread may have seen that somebody
// waits for events, who then finds no timer any more and sleeps without the role. A watcher
// would hide a fault here, because it looks again after its limit. A second worker as well,
// because the first one hands the role to it.
simulate_stalls!(
    a_timer_is_added_while_the_last_one_ends,
    (60, 25),
    CALM,
    |world, rng| {
        let mut rng = rng;
        let runtime = Arc::new(Builder::new(1).watch(None).build().unwrap());
        let clock = Clock::start(&world, runtime.spawner());
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let (here, pause) = (runtime.clone(), rng.below(8));
                thread::spawn(move || {
                    for _ in 0..4 {
                        here.block_on(sleep(Duration::from_millis(1)));
                        (0..pause).for_each(|_| thread::yield_now());
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        clock.stop();
    }
);
