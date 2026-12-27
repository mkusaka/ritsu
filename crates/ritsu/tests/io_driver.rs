//! Workers and local executors that wait for their own sockets.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use ritsu::{
    channel,
    coop::yield_now,
    io::{sleep, timeout, IoDriver, Listener, Stream, UnixStream},
    oneshot,
    runtime::ExperimentalBackend as Backend,
    LocalExecutor, Runtime,
};
use std::{
    future::{poll_fn, Future},
    io::Write,
    net::SocketAddr,
    os::fd::AsFd,
    pin::pin,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};
const LIMIT: Duration = Duration::from_secs(60);

const BACKENDS: &[Backend] = &[
    Backend::Mutex,
    #[cfg(target_has_atomic = "64")]
    Backend::Ticket,
    #[cfg(target_has_atomic = "64")]
    Backend::Inline,
    #[cfg(target_has_atomic = "64")]
    Backend::Atomic,
    #[cfg(target_has_atomic = "64")]
    Backend::AtomicSlots,
    #[cfg(target_has_atomic = "64")]
    Backend::Embedded,
];

fn runtime(backend: Backend, workers: usize, stealing: bool) -> Runtime {
    let runtime = Runtime::builder()
        .workers(workers)
        .capacity(128)
        .work_stealing(stealing)
        .experimental_backend(backend)
        .io_driver(IoDriver::Worker)
        .build()
        .unwrap();
    assert_eq!(runtime.polling_workers(), workers);
    runtime
}
fn every(workers: usize, test: impl Fn(Runtime)) {
    for &backend in BACKENDS {
        for stealing in [false, true] {
            println!("{backend:?} with {workers} workers, stealing {stealing}");
            test(runtime(backend, workers, stealing));
        }
    }
}
fn local() -> LocalExecutor {
    let executor = LocalExecutor::with_io_driver(IoDriver::Worker);
    assert!(executor.polls_io());
    executor
}
async fn within<T>(future: impl Future<Output = T>) -> T {
    timeout(LIMIT, future).await.expect("lost a wake")
}
fn listener() -> (Listener, SocketAddr) {
    let listener = Listener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}
async fn echo(mut stream: Stream) {
    let mut bytes = [0; 64];
    loop {
        let n = stream.read(&mut bytes).await.unwrap();
        if n == 0 {
            return;
        }
        stream.write_all(&bytes[..n]).await.unwrap();
    }
}
async fn trips(stream: &mut Stream, count: u32) {
    for i in 0..count {
        let mut bytes = [0; 4];
        stream.write_all(&i.to_le_bytes()).await.unwrap();
        stream.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, i.to_le_bytes());
    }
}
async fn connected() -> (Stream, Stream) {
    let (listener, address) = listener();
    let client = Stream::connect(address).await.unwrap();
    (client, listener.accept().await.unwrap().0)
}
/// Blocks the thread without knowing anything about Ritsu.
fn foreign_block_on<T>(future: impl Future<Output = T>) -> T {
    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut future = pin!(future);
    let end = Instant::now() + LIMIT;
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            return value;
        }
        thread::park_timeout(LIMIT);
        assert!(Instant::now() < end, "lost a wake");
    }
}

#[test]
fn accepted_sockets_follow_their_tasks() {
    every(3, |runtime| {
        let (listener, address) = listener();
        let spawner = runtime.spawner();
        let server = runtime
            .spawn(async move {
                let mut children = spawner.group();
                for _ in 0..12 {
                    let stream = listener.accept().await.unwrap().0;
                    children.spawn_wait(echo(stream)).await.unwrap();
                }
                children.join_all().await
            })
            .unwrap();
        let clients: Vec<_> = (0..12)
            .map(|i| {
                let task = async move {
                    let mut stream = Stream::connect(address).await.unwrap();
                    trips(&mut stream, 50).await;
                };
                runtime.spawner().spawn_on(i % 3, task).unwrap()
            })
            .collect();
        runtime.block_on(within(async {
            for client in clients {
                client.await.unwrap();
            }
            for child in server.await.unwrap() {
                child.unwrap();
            }
        }));
    });
}

#[test]
fn one_worker_mixes_sockets_timers_and_busy_tasks() {
    every(1, |runtime| {
        let stop = Arc::new(AtomicBool::new(false));
        let busy: Vec<_> = (0..3)
            .map(|_| {
                let stop = stop.clone();
                let spin = async move {
                    while !stop.load(Ordering::Relaxed) {
                        yield_now().await;
                    }
                };
                runtime.spawn(spin).unwrap()
            })
            .collect();
        let work = runtime
            .spawn(async {
                let (mut client, server) = connected().await;
                let mut echo = pin!(echo(server));
                let mut work = pin!(async {
                    for _ in 0..5 {
                        trips(&mut client, 10).await;
                        sleep(Duration::from_millis(1)).await;
                        let idle = timeout(Duration::from_millis(1), client.read(&mut [0])).await;
                        assert!(idle.is_err());
                    }
                });
                // Both halves of the exchange share one task.
                poll_fn(|cx| {
                    assert!(echo.as_mut().poll(cx).is_pending());
                    work.as_mut().poll(cx)
                })
                .await;
            })
            .unwrap();
        runtime.block_on(within(work)).unwrap();
        stop.store(true, Ordering::Relaxed);
        for task in busy {
            runtime.block_on(within(task)).unwrap();
        }
    });
}

/// Four tasks take long turns. The first one makes a socket ready in one of
/// them. Returns how many long turns start before the reader runs.
async fn turns_before_reader(spawn: impl Fn(Box<dyn Future<Output = ()> + Send + Unpin>)) -> usize {
    const BUSY: usize = 4;
    // A local pair is readable as soon as the write returns.
    let (client, mut server) = UnixStream::pair().unwrap();
    let turns = Arc::new(AtomicUsize::new(0));
    let sent = Arc::new(AtomicUsize::new(usize::MAX));
    let (reading, ready) = oneshot::channel();
    let (done, result) = oneshot::channel();
    let (seen, since) = (turns.clone(), sent.clone());
    spawn(Box::new(Box::pin(async move {
        let mut byte = [0];
        let mut read = pin!(server.read_exact(&mut byte));
        let mut reading = Some(reading);
        poll_fn(|cx| {
            let result = read.as_mut().poll(cx);
            if let Some(reading) = reading.take() {
                assert!(result.is_pending());
                reading.send(()).unwrap();
            }
            result
        })
        .await
        .unwrap();
        let started = seen.load(Ordering::SeqCst) - since.load(Ordering::SeqCst);
        done.send(started).unwrap();
    })));
    ready.await.unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let mut client = Some(client.as_fd().try_clone_to_owned().unwrap());
    for id in 0..BUSY {
        let (turns, sent, stop) = (turns.clone(), sent.clone(), stop.clone());
        let mut client = if id == 0 { client.take() } else { None };
        spawn(Box::new(Box::pin(async move {
            for turn in 0.. {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let count = turns.fetch_add(1, Ordering::SeqCst) + 1;
                // Every task had a long turn before this one.
                if turn == 2 {
                    if let Some(client) = client.take() {
                        std::os::unix::net::UnixStream::from(client)
                            .write_all(b"x")
                            .unwrap();
                        sent.store(count, Ordering::SeqCst);
                    }
                }
                // Longer than the owner may go without a look.
                thread::sleep(Duration::from_millis(2));
                yield_now().await;
            }
        })));
    }
    let started = result.await.unwrap();
    stop.store(true, Ordering::SeqCst);
    started
}

#[test]
fn an_event_keeps_its_place_among_long_turns() {
    // Three other tasks were queued before the event. The task that was
    // running when it arrived comes after it.
    let executor = Rc::new(local());
    let spawner = executor.clone();
    let turns = executor.run_until(within(async move {
        turns_before_reader(|task| spawner.spawn_local(task).detach()).await
    }));
    assert_eq!(turns, 3);
    every(2, |runtime| {
        let spawner = runtime.spawner();
        let turns = runtime.block_on(within(turns_before_reader(|task| {
            spawner.spawn_on(0, task).unwrap().detach();
        })));
        // Ticket queues have an order of their own, but no long wait.
        assert!(turns <= 8, "{turns} long turns before the event");
    });
}

#[test]
fn a_blocked_worker_does_not_stop_the_others() {
    every(2, |runtime| {
        let (listener, address) = listener();
        let spawner = runtime.spawner();
        // Accept on worker zero, so that its queue knows the sockets first.
        let accepted = spawner
            .spawn_on(0, async move {
                let client = Stream::connect(address).await.unwrap();
                (client, listener.accept().await.unwrap().0)
            })
            .unwrap();
        let (mut client, server) = runtime.block_on(within(accepted)).unwrap();
        let (release, blocked) = mpsc::channel::<()>();
        let (entered, running) = mpsc::channel();
        let blocker = spawner
            .spawn_on(0, async move {
                entered.send(()).unwrap();
                blocked.recv_timeout(LIMIT).unwrap();
            })
            .unwrap();
        running.recv_timeout(LIMIT).unwrap();
        let server = spawner.spawn_on(1, echo(server)).unwrap();
        let client = spawner
            .spawn_on(1, async move { trips(&mut client, 100).await })
            .unwrap();
        runtime.block_on(within(async {
            client.await.unwrap();
            server.await.unwrap();
        }));
        release.send(()).unwrap();
        runtime.block_on(within(blocker)).unwrap();
    });
}

#[test]
fn a_foreign_block_on_inside_a_task_makes_progress() {
    every(1, |runtime| {
        let task = async {
            foreign_block_on(async {
                let (mut client, server) = connected().await;
                let mut echo = pin!(echo(server));
                let mut work = pin!(trips(&mut client, 3));
                poll_fn(|cx| {
                    assert!(echo.as_mut().poll(cx).is_pending());
                    work.as_mut().poll(cx)
                })
                .await
            })
        };
        runtime
            .block_on(within(runtime.spawn(task).unwrap()))
            .unwrap();
    });
}

#[test]
fn halves_on_two_workers_stay_connected() {
    every(2, |runtime| {
        const TOTAL: usize = 1 << 19;
        let (client, server) = runtime.block_on(within(connected()));
        let (mut read, mut write) = client.into_split();
        let echo = runtime.spawner().spawn_on(0, echo(server)).unwrap();
        let writer = runtime
            .spawner()
            .spawn_on(0, async move {
                for _ in 0..TOTAL / 1024 {
                    write.write_all(&[7; 1024]).await.unwrap();
                }
            })
            .unwrap();
        let reader = runtime
            .spawner()
            .spawn_on(1, async move {
                let mut left = TOTAL;
                let mut bytes = [0; 1000];
                while left > 0 {
                    let n = read.read(&mut bytes).await.unwrap();
                    assert!(n > 0 && bytes[..n].iter().all(|&b| b == 7));
                    left -= n;
                }
            })
            .unwrap();
        runtime.block_on(within(async {
            writer.await.unwrap();
            reader.await.unwrap();
            echo.await.unwrap();
        }));
    });
}

#[test]
fn sockets_outlive_their_runtime_and_change_runtimes() {
    for &first in BACKENDS {
        for &second in BACKENDS {
            let old = runtime(first, 2, true);
            let (mut client, server) = old
                .block_on(within(old.spawn(connected()).unwrap()))
                .unwrap();
            let new = runtime(second, 2, false);
            let server = new.spawn(echo(server)).unwrap();
            // The client still has its home on the old runtime.
            drop(old);
            let mut client = new
                .block_on(within(
                    new.spawn(async move {
                        trips(&mut client, 5).await;
                        client
                    })
                    .unwrap(),
                ))
                .unwrap();
            // Then without any runtime, with and without an own driver.
            LocalExecutor::new().run_until(within(trips(&mut client, 5)));
            foreign_block_on(trips(&mut client, 5));
            local().run_until(within(trips(&mut client, 5)));
            drop(client);
            new.block_on(within(server)).unwrap();
        }
    }
}

#[test]
fn a_runtime_can_be_dropped_while_its_tasks_wait() {
    every(2, |runtime| {
        let (sent, received) = mpsc::channel();
        for id in 0..8 {
            let sent = sent.clone();
            let task = async move {
                let (mut client, server) = connected().await;
                sent.send(server).unwrap();
                let _ = client.read(&mut [0]).await;
            };
            runtime.spawner().spawn_on(id % 2, task).unwrap().detach();
        }
        let peers: Vec<_> = (0..8)
            .map(|_| received.recv_timeout(LIMIT).unwrap())
            .collect();
        runtime.shutdown();
        // Dropping the tasks closed their sockets.
        LocalExecutor::new().run_until(within(async {
            for mut peer in peers {
                assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            }
        }));
    });
}

/// Wakes a task when its value changes. Nothing else can save a lost wake.
#[derive(Default)]
struct Cell {
    value: AtomicUsize,
    waker: Mutex<Option<Waker>>,
}
impl Cell {
    fn set(&self, value: usize) {
        self.value.store(value, Ordering::Release);
        let waker = self.waker.lock().unwrap().take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
    async fn reach(&self, value: usize) {
        poll_fn(|cx| {
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            if self.value.load(Ordering::Acquire) >= value {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }
}
/// Varies the point at which the peer meets the parking thread.
fn pause(step: usize) {
    for _ in 0..(step * 7919) % 400 {
        std::hint::spin_loop();
    }
    if step.is_multiple_of(64) {
        thread::yield_now();
    }
}
async fn answer(ask: Arc<Cell>, reply: Arc<Cell>, count: usize) {
    for i in 1..=count {
        ask.reach(i).await;
        reply.set(i);
    }
}
fn question(ask: &Cell, reply: &Cell, count: usize) {
    for i in 1..=count {
        pause(i);
        ask.set(i);
        // No timer, because a timer would wake the owner too.
        let end = Instant::now() + LIMIT;
        while reply.value.load(Ordering::Acquire) < i {
            assert!(Instant::now() < end, "lost wake {i}");
            thread::yield_now();
        }
    }
}

#[test]
fn remote_wakes_race_with_parking() {
    const COUNT: usize = 1500;
    every(2, |runtime| {
        thread::scope(|scope| {
            for worker in [0, 0, 1] {
                let (ask, reply) = (Arc::<Cell>::default(), Arc::<Cell>::default());
                let task = answer(ask.clone(), reply.clone(), COUNT);
                runtime.spawner().spawn_on(worker, task).unwrap().detach();
                scope.spawn(move || question(&ask, &reply, COUNT));
            }
        });
    });
    // The root future and a local task of a standalone executor.
    for root in [true, false] {
        let (ask, reply) = (Arc::<Cell>::default(), Arc::<Cell>::default());
        let task = answer(ask.clone(), reply.clone(), 4 * COUNT);
        let asker = thread::spawn(move || question(&ask, &reply, 4 * COUNT));
        let executor = local();
        if root {
            executor.run_until(task);
        } else {
            let task = executor.spawn_local(task);
            executor.run_until(task).unwrap();
        }
        asker.join().unwrap();
    }
}

#[test]
fn spawns_and_steals_race_with_parking() {
    every(3, |runtime| {
        thread::scope(|scope| {
            for producer in 0..3 {
                let spawner = runtime.spawner();
                scope.spawn(move || {
                    for i in 0..400 {
                        pause(i + producer);
                        let (send, done) = mpsc::channel();
                        let job = async move { send.send(i).unwrap() };
                        let task = if i % 2 == 0 {
                            spawner.spawn_on(i % 3, job)
                        } else {
                            spawner.spawn_preferred(i % 3, job)
                        };
                        task.unwrap().detach();
                        assert_eq!(done.recv_timeout(LIMIT), Ok(i));
                    }
                });
            }
        });
        // Shutdown races with parking as well.
        runtime.shutdown();
    });
}

#[test]
fn a_blocked_owner_loses_unstarted_jobs_to_parked_thieves() {
    for &backend in BACKENDS {
        let runtime = runtime(backend, 2, true);
        let (release, blocked) = mpsc::channel::<()>();
        let (entered, running) = mpsc::channel();
        let blocker = runtime
            .spawner()
            .spawn_on(0, async move {
                entered.send(()).unwrap();
                blocked.recv_timeout(LIMIT).unwrap();
            })
            .unwrap();
        running.recv_timeout(LIMIT).unwrap();
        for i in 0..200 {
            // Let the thief park before some of the submissions.
            if i % 20 == 0 {
                thread::sleep(Duration::from_millis(1));
            }
            let (send, done) = mpsc::channel();
            let job = async move { send.send(()).unwrap() };
            runtime.spawner().spawn_preferred(0, job).unwrap().detach();
            done.recv_timeout(LIMIT).unwrap();
        }
        release.send(()).unwrap();
        runtime.block_on(within(blocker)).unwrap();
    }
}

#[test]
fn events_and_remote_wakes_arrive_together() {
    every(2, |runtime| {
        let (listener, address) = listener();
        let server = runtime
            .spawner()
            .spawn_on(
                1,
                async move { echo(listener.accept().await.unwrap().0).await },
            )
            .unwrap();
        let (send, receive) = channel::bounded::<u32>(4);
        let client = runtime
            .spawner()
            .spawn_on(0, async move {
                let mut stream = Stream::connect(address).await.unwrap();
                let mut sum = 0;
                while let Ok(value) = receive.recv().await {
                    stream.write_all(&value.to_le_bytes()).await.unwrap();
                    let mut bytes = [0; 4];
                    stream.read_exact(&mut bytes).await.unwrap();
                    sum += u32::from_le_bytes(bytes);
                }
                sum
            })
            .unwrap();
        let producer = thread::spawn(move || {
            local().run_until(within(async {
                for i in 0..1000 {
                    pause(i as usize);
                    send.send(i).await.unwrap();
                }
            }));
        });
        let sum = runtime.block_on(within(client)).unwrap();
        assert_eq!(sum, 999 * 1000 / 2);
        runtime.block_on(within(server)).unwrap();
        producer.join().unwrap();
    });
}

#[test]
fn a_local_executor_can_run_and_stop_repeatedly() {
    let executor = local();
    let (mut client, server) = executor.run_until(within(connected()));
    let server = executor.spawn_local(echo(server));
    for _ in 0..50 {
        executor.run_until(within(trips(&mut client, 2)));
        // Outside of run_until a tick may poll the server.
        executor.tick();
    }
    drop(client);
    executor.run_until(within(server)).unwrap();
}

#[test]
fn workers_poll_by_default_and_a_plain_local_executor_does_not() {
    assert_eq!(IoDriver::default(), IoDriver::Worker);
    let builder = || Runtime::builder().workers(2).capacity(4);
    for runtime in [
        Runtime::new(2, 4),
        Runtime::with_work_stealing(2, 4),
        builder().build(),
    ] {
        assert_eq!(runtime.unwrap().polling_workers(), 2);
    }
    let runtime = builder().io_driver(IoDriver::ReactorThread).build();
    assert_eq!(runtime.unwrap().polling_workers(), 0);
    assert!(!LocalExecutor::new().polls_io());
    assert!(!LocalExecutor::default().polls_io());
}

#[test]
fn no_more_ticks_after_shutdown_abandons_a_busy_io_callback() {
    struct Pause {
        owner: thread::ThreadId,
        entered: mpsc::Sender<()>,
        resume: Mutex<mpsc::Receiver<()>>,
        fallback: AtomicBool,
    }
    impl Wake for Pause {
        fn wake(self: Arc<Self>) {
            if thread::current().id() != self.owner {
                self.fallback.store(true, Ordering::Release);
                return;
            }
            self.entered.send(()).unwrap();
            self.resume.lock().unwrap().recv_timeout(LIMIT).unwrap();
        }
    }

    for &backend in BACKENDS {
        let rt = runtime(backend, 1, false);
        let (entered, inside) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let resumed = Arc::new(AtomicBool::new(false));
        let check = resumed.clone();
        let task = rt
            .spawn(async move {
                let pause = Arc::new(Pause {
                    owner: thread::current().id(),
                    entered,
                    resume: Mutex::new(resume),
                    fallback: AtomicBool::new(false),
                });
                let wake = Waker::from(pause.clone());
                loop {
                    let (server, address) = listener();
                    let mut accept = pin!(server.accept());
                    assert!(accept
                        .as_mut()
                        .poll(&mut Context::from_waker(&wake))
                        .is_pending());
                    let _peer = std::net::TcpStream::connect(address).unwrap();
                    // Keep the owner busy. If the helper won this event,
                    // retry with a fresh socket instead of testing its thread.
                    loop {
                        yield_now().await;
                        if check.load(Ordering::Acquire) {
                            return;
                        }
                        if pause.fallback.swap(false, Ordering::AcqRel) {
                            break;
                        }
                    }
                }
            })
            .unwrap();
        inside.recv_timeout(LIMIT).unwrap();
        let error = rt.shutdown_timeout(Duration::ZERO).unwrap_err();
        assert_eq!(error.workers().len(), 1);
        resumed.store(true, Ordering::Release);
        release.send(()).unwrap();
        let result = LocalExecutor::new().run_until(within(task));
        assert!(result.unwrap_err().is_cancelled());
    }
}
