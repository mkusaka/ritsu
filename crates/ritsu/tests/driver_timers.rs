//! Timers on workers and local executors that sleep until their own deadlines.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use ritsu::{
    coop::yield_now,
    io::{sleep, timeout, Interval, IoDriver, Timer, UnixStream},
    runtime::ExperimentalBackend as Backend,
    LocalExecutor, Runtime,
};
use std::{
    future::{poll_fn, Future},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};
const LIMIT: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);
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

fn runtime(backend: Backend, workers: usize) -> Runtime {
    let runtime = Runtime::builder()
        .workers(workers)
        .capacity(256)
        .experimental_backend(backend)
        .io_driver(IoDriver::Worker)
        .build()
        .unwrap();
    assert_eq!(runtime.polling_workers(), workers);
    runtime
}
fn every(workers: usize, test: impl Fn(Runtime)) {
    for &backend in BACKENDS {
        println!("{backend:?} with {workers} workers");
        test(runtime(backend, workers));
    }
}
fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
/// Waits on the reactor and timer threads, so nothing here hides a lost wake.
fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("lost a wake")
}
/// A small generator, so that every run takes the same choices.
struct Dice(u64);
impl Dice {
    fn below(&mut self, end: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 33) % end
    }
}
/// A sleep that must not end early.
async fn exact(wait: Duration) {
    let start = Instant::now();
    sleep(wait).await;
    assert!(start.elapsed() >= wait, "woke up early");
}

#[test]
fn many_sleeps_beside_sockets_and_busy_tasks() {
    every(2, |runtime| {
        let stop = Arc::new(AtomicBool::new(false));
        let mut tasks = Vec::new();
        for id in 0..120 {
            let job = async move {
                let mut dice = Dice(id);
                for _ in 0..20 {
                    exact(Duration::from_micros(dice.below(3000))).await;
                }
            };
            let task = runtime.spawner().spawn_on(id as usize % 2, job);
            tasks.push(task.unwrap());
        }
        let socket = async {
            let (mut a, mut b) = UnixStream::pair().unwrap();
            for _ in 0..20 {
                let idle = timeout(ms(1), a.read(&mut [0])).await;
                assert!(idle.is_err());
                b.write_all(b"x").await.unwrap();
                timeout(HOUR, a.read_exact(&mut [0]))
                    .await
                    .unwrap()
                    .unwrap();
            }
        };
        tasks.push(runtime.spawner().spawn_on(0, socket).unwrap());
        let ticks = async {
            let mut every = Interval::new(ms(1)).unwrap();
            for _ in 0..30 {
                let due = every.tick().await.unwrap();
                assert!(Instant::now() >= due);
            }
        };
        tasks.push(runtime.spawner().spawn_on(1, ticks).unwrap());
        let busy = stop.clone();
        let busy = runtime.spawner().spawn_on(1, async move {
            while !busy.load(Ordering::Relaxed) {
                yield_now().await;
            }
        });
        within(async {
            for task in tasks {
                task.await.unwrap();
            }
            stop.store(true, Ordering::Relaxed);
            busy.unwrap().await.unwrap();
        });
    });
}

/// Polls a timer that other threads reset, move and drop.
struct Shared {
    timer: Mutex<Option<Timer>>,
    reader: Mutex<Option<Waker>>,
    fired: AtomicUsize,
}
impl Shared {
    async fn wait(self: Arc<Self>) {
        poll_fn(|cx| {
            // Before the timer, so that a reset after the poll is seen.
            *self.reader.lock().unwrap() = Some(cx.waker().clone());
            let mut timer = self.timer.lock().unwrap();
            let Some(timer) = timer.as_mut() else {
                return Poll::Ready(());
            };
            while let Poll::Ready(due) = Pin::new(&mut *timer).poll(cx) {
                assert!(Instant::now() >= due, "fired early");
                self.fired.fetch_add(1, Ordering::Relaxed);
                timer.set_after(ms(1));
            }
            Poll::Pending
        })
        .await
    }
    fn change(&self, change: impl FnOnce(&mut Option<Timer>)) {
        change(&mut self.timer.lock().unwrap());
        let reader = self.reader.lock().unwrap().take();
        if let Some(reader) = reader {
            reader.wake();
        }
    }
}

#[test]
fn other_threads_reset_move_and_drop_timers() {
    every(2, |runtime| {
        let timers: Vec<_> = (0..32)
            .map(|_| {
                Arc::new(Shared {
                    timer: Mutex::new(Some(Timer::after(ms(1)))),
                    reader: Mutex::default(),
                    fired: AtomicUsize::new(0),
                })
            })
            .collect();
        let tasks: Vec<_> = timers
            .iter()
            .enumerate()
            .map(|(id, timer)| {
                let wait = timer.clone().wait();
                runtime.spawner().spawn_on(id % 2, wait).unwrap()
            })
            .collect();
        thread::scope(|scope| {
            for seed in 0..3 {
                let timers = &timers;
                scope.spawn(move || {
                    let mut dice = Dice(seed);
                    for _ in 0..4000 {
                        let timer = &timers[dice.below(32) as usize];
                        timer.change(|slot| {
                            let timer = slot.as_mut().unwrap();
                            match dice.below(5) {
                                0 => timer.set_after(Duration::from_micros(dice.below(500))),
                                1 => timer.set_after(HOUR),
                                2 => timer.set_at(Instant::now()),
                                // Take the registration away from the owner.
                                3 => {
                                    let mut cx = Context::from_waker(Waker::noop());
                                    if Pin::new(&mut *timer).poll(&mut cx).is_ready() {
                                        timer.set_after(Duration::ZERO);
                                    }
                                }
                                _ => *timer = Timer::after(Duration::from_micros(200)),
                            }
                        });
                    }
                });
            }
        });
        // Whatever happened, each timer still works.
        for timer in &timers {
            timer.change(|slot| slot.as_mut().unwrap().set_after(ms(1)));
            let before = timer.fired.load(Ordering::Relaxed);
            let end = Instant::now() + LIMIT;
            while timer.fired.load(Ordering::Relaxed) < before + 2 {
                assert!(Instant::now() < end, "a timer was lost");
                thread::yield_now();
            }
        }
        for timer in &timers {
            timer.change(|slot| *slot = None);
        }
        within(async {
            for task in tasks {
                task.await.unwrap();
            }
        });
    });
}

#[test]
fn a_timer_started_on_one_worker_finishes_elsewhere() {
    every(2, |runtime| {
        for round in 0..20 {
            let (send, moved) = mpsc::channel();
            let first = runtime.spawner().spawn_on(0, async move {
                let mut timer = Timer::after(ms(1 + round % 3));
                let early = poll_fn(|cx| Poll::Ready(Pin::new(&mut timer).poll(cx))).await;
                send.send((timer, early.is_ready())).unwrap();
            });
            within(first.unwrap()).unwrap();
            let (timer, done) = moved.recv().unwrap();
            if done {
                continue;
            }
            let due = match round % 3 {
                0 => within(runtime.spawner().spawn_on(1, timer).unwrap()).unwrap(),
                1 => within(timer),
                _ => runtime.block_on(timer),
            };
            assert!(Instant::now() >= due);
        }
    });
}

#[test]
fn a_runtime_stops_with_timers_pending() {
    every(2, |runtime| {
        let alive = Arc::new(());
        let (send, kept) = mpsc::channel();
        for id in 0..16 {
            let (alive, send) = (alive.clone(), send.clone());
            let job = async move {
                let mut timer = Timer::after(HOUR);
                poll_fn(|cx| {
                    assert!(Pin::new(&mut timer).poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
                send.send(timer).unwrap();
                sleep(HOUR).await;
                drop(alive);
            };
            runtime.spawner().spawn_on(id % 2, job).unwrap().detach();
        }
        let mut kept: Vec<_> = (0..16).map(|_| kept.recv_timeout(LIMIT).unwrap()).collect();
        let start = Instant::now();
        runtime.shutdown();
        assert!(start.elapsed() < LIMIT);
        assert_eq!(Arc::strong_count(&alive), 1);
        // Registered with a worker that is gone.
        let mut last = kept.pop().unwrap();
        drop(kept);
        last.set_after(ms(1));
        within(last);
    });
}

#[test]
fn a_blocked_worker_delays_a_timer_but_does_not_lose_it() {
    struct Flag(mpsc::Sender<()>);
    impl Wake for Flag {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }
    every(1, |runtime| {
        let task = runtime.spawn(async {
            // Blocks the worker, as an executor that knows nothing of Ritsu.
            let (send, woken) = mpsc::channel();
            let waker = Waker::from(Arc::new(Flag(send)));
            let mut timer = Timer::after(ms(2));
            let mut cx = Context::from_waker(&waker);
            while Pin::new(&mut timer).poll(&mut cx).is_pending() {
                woken.recv_timeout(LIMIT).expect("nobody fired the timer");
            }
        });
        within(task.unwrap()).unwrap();
    });
}

#[test]
fn remote_wakes_race_with_deadlines() {
    // The peer answers around the moment the timeout of the owner ends.
    every(2, |runtime| {
        let (ask, asked) = mpsc::channel::<Waker>();
        let peer = thread::spawn(move || {
            let mut dice = Dice(1);
            for waker in asked {
                for _ in 0..dice.below(20_000) {
                    std::hint::spin_loop();
                }
                waker.wake();
            }
        });
        let tasks: Vec<_> = (0..2)
            .map(|worker| {
                let ask = ask.clone();
                let job = async move {
                    for _ in 0..500 {
                        let mut asked = false;
                        let wake = poll_fn(|cx| {
                            if std::mem::replace(&mut asked, true) {
                                return Poll::Ready(());
                            }
                            ask.send(cx.waker().clone()).unwrap();
                            Poll::Pending
                        });
                        let _ = timeout(Duration::from_micros(50), wake).await;
                    }
                };
                runtime.spawner().spawn_on(worker, job).unwrap()
            })
            .collect();
        drop(ask);
        within(async {
            for task in tasks {
                task.await.unwrap();
            }
        });
        peer.join().unwrap();
    });
}

#[test]
fn a_local_executor_keeps_timers_across_runs() {
    let executor = LocalExecutor::with_io_driver(IoDriver::Worker);
    let done = std::rc::Rc::new(std::cell::Cell::new(0));
    let tasks: Vec<_> = (0..10u64)
        .map(|i| {
            let done = done.clone();
            executor.spawn_local(async move {
                exact(ms(5 + i)).await;
                done.set(done.get() + 1);
            })
        })
        .collect();
    // Each return hands the timers over, each call takes them back.
    for _ in 0..20 {
        executor.run_until(exact(Duration::from_micros(300)));
        // Outside of run_until they wait with the timer thread.
        while executor.tick() {}
    }
    executor.run_until(async {
        for task in tasks {
            task.await.unwrap();
        }
    });
    assert_eq!(done.get(), 10);
}
