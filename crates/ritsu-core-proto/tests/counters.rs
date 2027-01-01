//! What a runtime does, and what it does not do while nothing happens, by the counters of the
//! whole process.
//!
//! So every test here goes through [`alone`], and no test that starts a runtime may be added
//! without it. It works however many threads the caller gives to the tests.
#![cfg(all(feature = "counters", not(miri)))]
use ritsu_core_proto::{
    net::TcpListener,
    runtime::{counts, Builder, Spread},
    source::sleep,
    unix::UnixStream,
};
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    os::unix::net,
    pin::pin,
    sync::{mpsc, Mutex},
    task::Poll,
    thread,
    time::{Duration, Instant},
};

/// Run one test at a time. Its runtimes have ended when it returns, because dropping one waits for
/// its workers. Ends the process instead of waiting forever.
fn alone(test: impl FnOnce()) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _alone = LOCK.lock().unwrap_or_else(|failed| failed.into_inner());
    let (ended, wait) = mpsc::channel::<()>();
    thread::spawn(move || {
        if wait.recv_timeout(Duration::from_secs(60)) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("no progress");
            std::process::abort();
        }
    });
    test();
    drop(ended);
}

fn count(wanted: &str) -> u64 {
    let counts = counts();
    counts.iter().find(|(name, _)| *name == wanted).unwrap().1
}

/// Waits for a connection and keeps it.
async fn listen(address: mpsc::Sender<SocketAddr>) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    address.send(listener.local_addr().unwrap()).unwrap();
    let mut stream = listener.accept().await.unwrap();
    let _ = stream.read(&mut [0]).await;
}

fn lookouts() -> usize {
    ritsu_core_proto::metrics::workers()
        .iter()
        .filter(|(worker, _)| *worker == usize::MAX)
        .count()
}

#[test]
fn the_limit_stops_the_lookout_before_a_stuck_worker_returns() {
    alone(|| {
        let runtime = Builder::new(1).build().unwrap();
        let (send, entered) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let task = runtime.spawn(async move {
            send.send(()).unwrap();
            wait.recv().unwrap();
        });
        entered.recv().unwrap();
        while lookouts() == 0 {
            thread::yield_now();
        }
        assert_eq!(runtime.shutdown(Duration::ZERO).unwrap_err().workers, [0]);
        while lookouts() != 0 {
            thread::yield_now();
        }
        assert!(!task.is_finished());
        release.send(()).unwrap();
        ritsu_core_proto::runtime::block_on(task).unwrap();
        while !ritsu_core_proto::metrics::workers().is_empty() {
            thread::yield_now();
        }
    });
}

#[test]
fn an_idle_runtime_with_a_socket_rests() {
    let builder = Builder::new(2);
    #[cfg(feature = "own-event-queues")]
    let builder = builder.own_event_queues();
    alone(|| {
        let runtime = builder.build().unwrap();
        let (send, address) = mpsc::channel();
        runtime.spawn(listen(send)).detach();
        let _client = TcpStream::connect(address.recv().unwrap()).unwrap();
        let looks = || count("looks");
        thread::sleep(Duration::from_millis(300));
        let idle = || (looks(), count("lookout_wakes"), count("lookout_looks"));
        let before = idle();
        assert_eq!(lookouts(), 1);
        thread::sleep(Duration::from_secs(1));
        let after = idle();
        println!(
            "idle second: worker looks {}, lookout wakes {}, lookout looks {}",
            after.0 - before.0,
            after.1 - before.1,
            after.2 - before.2
        );
        assert_eq!(after, before, "nobody looks while all sleep");
        drop(runtime);
        assert_eq!(lookouts(), 0);
    });
}

#[cfg(feature = "adaptive-lookout")]
#[test]
fn the_default_sleeper_has_no_patrol_deadline() {
    let builder = Builder::new(2);
    #[cfg(feature = "own-event-queues")]
    let builder = builder.own_event_queues();
    alone(|| {
        let runtime = builder.build().unwrap();
        let (started, running) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let task = runtime.spawn(async move {
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        running.recv().unwrap();
        let (wakes, limits) = (count("lookout_wakes"), count("limits"));
        while count("lookout_wakes") < wakes + 3 {
            thread::sleep(Duration::from_millis(1));
        }
        let found = count("limits");
        release.send(()).unwrap();
        runtime.block_on(task).unwrap();
        assert_eq!(
            found, limits,
            "a sleeping worker patrolled beside the lookout"
        );
    });
}

#[cfg(feature = "own-event-queues")]
#[test]
fn busy_workers_do_not_patrol_in_the_join() {
    alone(|| {
        let runtime = Builder::new(2).own_event_queues().build().unwrap();
        let (ready, running) = mpsc::channel();
        let before = count("looks");
        let tasks: Vec<_> = (0..2)
            .map(|_| {
                let ready = ready.clone();
                runtime.spawn(async move {
                    ready.send(()).unwrap();
                    loop {
                        ritsu::coop::yield_now().await;
                    }
                })
            })
            .collect();
        for _ in 0..2 {
            running.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        // Long enough for multiple active lookout ticks, and many worker patrols in the control.
        thread::sleep(Duration::from_millis(40));
        assert_eq!(count("looks"), before);
        drop(tasks);
        drop(runtime);
    });
}

/// A running lookout can be inside a foreign callback when the only helper parks.
#[cfg(feature = "replacement-candidate")]
#[test]
fn a_shared_lookout_callback_delays_help_to_a_parked_worker() {
    use ritsu_core_proto::runtime::Spawner;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering::Relaxed},
            Arc,
        },
        task::{Context, Wake, Waker},
    };

    struct HoldsLookout {
        entered: mpsc::Sender<bool>,
        release: Mutex<mpsc::Receiver<()>>,
        steps: Arc<AtomicUsize>,
    }
    impl Wake for HoldsLookout {
        fn wake(self: Arc<Self>) {
            let is_lookout = thread::current()
                .name()
                .is_some_and(|name| name.ends_with("-lookout"));
            let _ = self.entered.send(is_lookout);
            let release = self.release.lock().unwrap();
            while release.try_recv() == Err(mpsc::TryRecvError::Empty) {
                self.steps.fetch_add(1, Relaxed);
                thread::yield_now();
            }
        }
    }

    alone(|| {
        const LIMIT: Duration = Duration::from_secs(10);
        let until = |ready: &dyn Fn() -> bool| {
            let deadline = Instant::now() + LIMIT;
            while !ready() {
                assert!(Instant::now() < deadline, "no progress in the fixture");
                thread::yield_now();
            }
        };
        let sleeps = || count("sleep_work") + count("sleep_event");
        let before = sleeps();
        let runtime = Builder::new(2)
            .replacement_candidate(false)
            .build()
            .unwrap();
        until(&|| sleeps() >= before + 2);

        let (finish_poll, helper_gate) = mpsc::channel::<()>();
        let (ready, awake) = mpsc::channel();
        let helper = runtime.spawn(async move {
            ready.send(thread::current().id()).unwrap();
            let _ = helper_gate.recv();
        });
        let helper_id = awake.recv_timeout(LIMIT).unwrap();

        let steps = Arc::new(AtomicUsize::new(0));
        let (entered, in_callback) = mpsc::channel();
        let (finish_callback, release) = mpsc::channel();
        let waker = Waker::from(Arc::new(HoldsLookout {
            entered,
            release: Mutex::new(release),
            steps: steps.clone(),
        }));
        let (publish, publish_now) = mpsc::channel::<()>();
        let (queued, child) = mpsc::channel();
        let (finish_owner, owner_gate) = mpsc::channel::<()>();
        let owner = runtime.spawn(async move {
            let mut timer = pin!(sleep(Duration::from_millis(20)));
            assert!(timer
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            if publish_now.recv().is_ok() {
                let child = Spawner::current()
                    .unwrap()
                    .spawn(async { thread::current().id() });
                let _ = queued.send((Instant::now(), child));
                let _ = owner_gate.recv();
            }
        });
        assert!(in_callback.recv_timeout(LIMIT).unwrap(), "not the lookout");
        let before = sleeps();
        finish_poll.send(()).unwrap();
        runtime.block_on(helper).unwrap();
        until(&|| sleeps() > before);

        let (calls, looks, moves, ticks) = (
            count("calls"),
            count("lookout_looks"),
            count("moves"),
            steps.load(Relaxed),
        );
        publish.send(()).unwrap();
        let (since, child) = child.recv_timeout(LIMIT).unwrap();
        // No helper turns or owed resumes occur in this window.
        let (t, s) = (Duration::from_millis(1), Duration::from_millis(1));
        let nominal = 2 * (Duration::from_millis(1) + 32 * t + s);
        thread::sleep(Duration::from_millis(200));
        assert!(!child.is_finished());
        assert_eq!(count("calls"), calls);
        assert_eq!(count("moves"), moves);
        assert_eq!(count("lookout_looks"), looks);
        assert!(steps.load(Relaxed) > ticks, "the callback was not running");
        let elapsed = since.elapsed();
        assert!(elapsed > nominal);
        println!("{nominal:?} by the old expression; still queued after {elapsed:?}");

        finish_callback.send(()).unwrap();
        until(&|| child.is_finished());
        assert_eq!(runtime.block_on(child).unwrap(), helper_id);
        assert!(!owner.is_finished());
        finish_owner.send(()).unwrap();
        runtime.block_on(owner).unwrap();
    });
}

/// The middle worker can patrol without looking past the next changing turn.
#[cfg(feature = "replacement-candidate")]
#[test]
fn shared_busy_patrol_can_skip_the_blocked_owner() {
    use ritsu_core_proto::{local::spawn_local, runtime::Spawner};

    alone(|| {
        const LIMIT: Duration = Duration::from_secs(10);
        const CLOCK_TURNS: u32 = 32;
        const LOOKS: u32 = 16;
        let runtime = Builder::new(3)
            .replacement_candidate(false)
            .build()
            .unwrap();
        // Submit to parked workers so the setup tasks wake their own queues
        // instead of being offered as spare work during startup.
        let deadline = Instant::now() + LIMIT;
        while ritsu_core_proto::metrics::workers()
            .iter()
            .filter(|(_, totals)| {
                totals
                    .iter()
                    .any(|&(name, n)| matches!(name, "sleep_event" | "sleep_work") && n != 0)
            })
            .count()
            != 3
        {
            assert!(Instant::now() < deadline, "workers did not park at startup");
            thread::yield_now();
        }
        let (queue, wait) = mpsc::channel::<()>();
        let (release, hold) = mpsc::channel::<()>();
        let (ready, awake) = mpsc::channel();
        let (queued, child) = mpsc::channel();
        let owner = runtime.spawn(async move {
            ready.send(thread::current().id()).unwrap();
            if wait.recv().is_ok() {
                let child = Spawner::current()
                    .unwrap()
                    .spawn(async { thread::current().id() });
                queued.send(child).unwrap();
                let _ = hold.recv();
            }
        });
        let owner_id = awake.recv_timeout(LIMIT).unwrap();

        // Outside submissions rotate through owner, middle, and next in that order.
        // A command advances exactly this many turns of one pinned helper.
        let helper = || {
            let (run, steps) = mpsc::channel::<u32>();
            let (ready, stopped) = mpsc::channel();
            runtime
                .spawn(async move {
                    spawn_local(async move {
                        while ready.send(thread::current().id()).is_ok() {
                            let Ok(turns) = steps.recv() else { break };
                            for _ in 0..turns {
                                ritsu::coop::yield_now().await;
                            }
                        }
                    })
                    .detach();
                })
                .detach();
            let id = stopped.recv_timeout(LIMIT).unwrap();
            (id, move |turns| {
                run.send(turns).unwrap();
                assert_eq!(stopped.recv_timeout(LIMIT).unwrap(), id);
            })
        };
        let (middle_id, middle) = helper();
        let (next_id, next) = helper();
        assert_ne!(middle_id, owner_id);
        assert_ne!(next_id, owner_id);
        assert_ne!(middle_id, next_id);

        // Align the next worker to a real clock read before the child is queued.
        // It can then take LOOKS more turns without a due patrol of its own.
        std::thread::sleep(Duration::from_millis(2));
        let before = count("looks");
        for _ in 0..CLOCK_TURNS {
            next(1);
            if count("looks") != before {
                break;
            }
        }
        assert_eq!(count("looks"), before + 1);
        queue.send(()).unwrap();
        let child = child.recv_timeout(LIMIT).unwrap();

        for _ in 0..LOOKS {
            next(1);
            std::thread::sleep(Duration::from_millis(2));
            let (looks, reads) = (count("looks"), count("reads"));
            middle(CLOCK_TURNS);
            assert_eq!(count("looks"), looks + 1);
            assert_eq!(count("reads"), reads + 1, "patrol stops at the next peer");
            assert!(!child.is_finished());
        }
        assert_eq!(count("looks"), before + 1 + u64::from(LOOKS));

        // With the next worker held at one turn, the same middle worker can
        // look past it and take the child.
        for _ in 0..2 {
            std::thread::sleep(Duration::from_millis(2));
            middle(CLOCK_TURNS);
        }
        drop(middle);
        let deadline = Instant::now() + LIMIT;
        while !child.is_finished() {
            assert!(
                Instant::now() < deadline,
                "the middle worker did not take the child"
            );
            thread::yield_now();
        }
        assert_eq!(runtime.block_on(child).unwrap(), middle_id);
        drop(next);
        release.send(()).unwrap();
        runtime.block_on(owner).unwrap();
    });
}

/// A confirmed offer is not a steal: with both owned-queue workers awake,
/// the lookout cannot call anyone, and the busy helper never patrols.
#[cfg(feature = "replacement-candidate")]
#[test]
fn owned_lookout_repeatedly_offers_a_lone_task_without_a_thief() {
    use ritsu_core_proto::runtime::Spawner;
    use std::sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    };

    alone(|| {
        const LIMIT: Duration = Duration::from_secs(10);
        const CONFIRMATIONS: u64 = 16;
        let runtime = Builder::new(2).replacement_candidate(true).build().unwrap();
        let (stop, running) = mpsc::channel::<()>();
        let (ready, helper) = mpsc::channel();
        let polls = Arc::new(AtomicUsize::new(0));
        let spins = polls.clone();
        runtime
            .block_on(runtime.spawn(async move {
                ritsu_core_proto::local::spawn_local(async move {
                    ready.send(thread::current().id()).unwrap();
                    while running.try_recv() == Err(mpsc::TryRecvError::Empty) {
                        spins.fetch_add(1, Relaxed);
                        ritsu::coop::yield_now().await;
                    }
                })
                .detach();
            }))
            .unwrap();
        let helper = helper.recv_timeout(LIMIT).unwrap();

        let (release, hold) = mpsc::channel::<()>();
        let (ready, blocked) = mpsc::channel();
        // The next outside submission goes to the other worker.
        let victim = runtime.spawn(async move {
            let child = Spawner::current()
                .unwrap()
                .spawn(async { thread::current().id() });
            ready.send((thread::current().id(), child)).unwrap();
            let _ = hold.recv();
        });
        let (owner, child) = blocked.recv_timeout(LIMIT).unwrap();
        assert_ne!(owner, helper);

        let finds = count("lookout_finds");
        let before = polls.load(Relaxed);
        let deadline = Instant::now() + LIMIT;
        while count("lookout_finds") - finds < CONFIRMATIONS || polls.load(Relaxed) <= before {
            assert!(!child.is_finished(), "the busy helper stole the child");
            assert!(
                Instant::now() < deadline,
                "lookout or helper made no progress"
            );
            thread::yield_now();
        }
        assert!(
            !child.is_finished(),
            "confirmations alone must not count as a steal"
        );

        // Change only the helper's availability. It can now search instead
        // of polling its pinned task, and the offered child runs there.
        stop.send(()).unwrap();
        let deadline = Instant::now() + LIMIT;
        while !child.is_finished() {
            assert!(
                Instant::now() < deadline,
                "the searching helper did not take the offer"
            );
            thread::yield_now();
        }
        assert!(!victim.is_finished());
        assert_eq!(runtime.block_on(child).unwrap(), helper);
        release.send(()).unwrap();
        runtime.block_on(victim).unwrap();
    });
}

#[test]
fn socket_reply_counts_after_idle() {
    alone(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (send, address) = mpsc::channel();
        let server = runtime.spawn(async move {
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
            send.send(listener.local_addr().unwrap()).unwrap();
            let mut stream = listener.accept().await.unwrap();
            for _ in 0..1000 {
                let mut byte = [0];
                assert_eq!(stream.read(&mut byte).await.unwrap(), 1);
                stream.write_all(&byte).await.unwrap();
            }
        });
        let mut client = TcpStream::connect(address.recv().unwrap()).unwrap();
        thread::sleep(Duration::from_millis(300));
        let before = counts();
        for i in 0..1000 {
            client.write_all(&[i as u8]).unwrap();
            let mut byte = [0];
            client.read_exact(&mut byte).unwrap();
            assert_eq!(byte, [i as u8]);
        }
        runtime.block_on(server).unwrap();
        for ((name, start), (_, end)) in before.into_iter().zip(counts()) {
            if matches!(
                name,
                "locks"
                    | "sleeps"
                    | "polls"
                    | "lookout_wakes"
                    | "lookout_locks"
                    | "lookout_signals"
                    | "fetches"
            ) {
                println!("{name}: {} per 1000 socket replies", end - start);
                if name == "lookout_signals" {
                    assert!(end > start, "first departure did not end rest");
                }
            }
        }
    });
}

#[test]
fn ready_replies_never_park() {
    alone(|| {
        let runtime = Builder::new(1).build().unwrap();
        runtime
            .block_on(runtime.spawn(async {
                let before = counts();
                let mut replies = 0;
                poll_fn(|cx| {
                    if replies == 1000 {
                        return Poll::Ready(());
                    }
                    replies += 1;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                })
                .await;
                for ((name, start), (_, end)) in before.into_iter().zip(counts()) {
                    let off_path = matches!(
                        name,
                        "sleeps" | "fetches" | "lookout_locks" | "lookout_signals"
                    );
                    if off_path || (end != start && !name.ends_with("_ns")) {
                        println!("{name}: {} per {replies} ready replies", end - start);
                    }
                    if off_path {
                        assert_eq!(end, start, "{name}");
                    }
                }
            }))
            .unwrap();
    });
}

/// After its source is gone, a duplicate that is still open wakes nobody.
#[test]
fn a_duplicate_of_a_dropped_source_wakes_nobody() {
    alone(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (mut client, server) = net::UnixStream::pair().unwrap();
        let duplicate = server.try_clone().unwrap();
        // Keeps the event queue in use.
        let (send, address) = mpsc::channel();
        runtime.spawn(listen(send)).detach();
        address.recv().unwrap();
        runtime
            .block_on(runtime.spawn(async move {
                let mut stream = UnixStream::from_std(server).unwrap();
                stream.write_all(b"x").await.unwrap();
                // Only a read that waits is registered.
                let mut byte = [0];
                let mut read = pin!(stream.read(&mut byte));
                poll_fn(|context| {
                    assert!(read.as_mut().poll(context).is_pending());
                    Poll::Ready(())
                })
                .await;
            }))
            .unwrap();
        client.read_exact(&mut [0]).unwrap();
        let sleeps = || count("sleeps");
        // All asleep, and nothing changes any more.
        thread::sleep(Duration::from_millis(300));
        let before = sleeps();
        for _ in 0..20 {
            client.write_all(b"y").unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(sleeps(), before);
        drop(duplicate);
    });
}

/// Many timers end together while all workers have work. Only the variants for that give some of
/// their tasks to another worker.
#[test]
fn only_a_spread_batch_goes_to_other_workers() {
    alone(|| {
        for spread in [
            Spread::Own,
            Spread::Stay,
            Spread::Surplus,
            Spread::Shortest,
            Spread::Home,
        ] {
            let runtime = Builder::new(3).spread(spread).build().unwrap();
            let before = count("pushed");
            let work = || async {
                for _ in 0..50 {
                    sleep(Duration::from_millis(1)).await;
                    let begin = Instant::now();
                    while begin.elapsed() < Duration::from_micros(20) {}
                }
            };
            let tasks: Vec<_> = (0..100).map(|_| runtime.spawn(work())).collect();
            runtime.block_on(async {
                for task in tasks {
                    task.await.unwrap();
                }
            });
            drop(runtime);
            let gives = matches!(spread, Spread::Surplus | Spread::Shortest | Spread::Home);
            assert_eq!(count("pushed") > before, gives, "{spread:?}");
        }
    });
}
