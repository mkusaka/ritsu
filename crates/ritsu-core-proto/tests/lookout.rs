//! Foreign waits inside the last running turn. No other executor drives the runtime.
#![cfg(not(miri))]
#[cfg(unix)]
use ritsu_core_proto::net::TcpListener;
use ritsu_core_proto::{
    runtime::Builder,
    source::{sleep, Sleep},
};
#[cfg(unix)]
use std::net::TcpStream;
use std::{
    future::Future,
    pin::pin,
    sync::{mpsc, Arc},
    task::{Context, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(5);

fn builder(workers: usize) -> Builder {
    let builder = Builder::new(workers);
    #[cfg(feature = "replacement-candidate")]
    let builder = builder.replacement_candidate(
        std::env::var("RITSU_TEST_CANDIDATE_LAYOUT").as_deref() != Ok("shared"),
    );
    #[cfg(all(feature = "own-event-queues", not(feature = "replacement-candidate")))]
    let builder = builder.own_event_queues();
    builder
}

struct Flag(mpsc::Sender<(thread::Thread, Instant)>);
impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send((thread::current(), Instant::now()));
    }
}

// A lost wake fails at LIMIT. The caller can check who delivered the wake.
fn foreign_block_on<F: Future>(future: F, ready: impl FnOnce()) -> (F::Output, thread::Thread) {
    let (value, (thread, _)) = observed(future, ready);
    (value, thread)
}

fn observed<F: Future>(future: F, ready: impl FnOnce()) -> (F::Output, (thread::Thread, Instant)) {
    let (send, woken) = mpsc::channel();
    let waker = Waker::from(Arc::new(Flag(send)));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    assert!(future.as_mut().poll(&mut cx).is_pending());
    ready();
    loop {
        let from = woken.recv_timeout(LIMIT).expect("a wake was lost");
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return (value, from);
        }
    }
}

fn served(workers: usize, test: fn() -> thread::Thread) {
    let runtime = builder(workers).thread_name("blocked").build().unwrap();
    let mut others = Vec::new();
    for _ in 1..workers {
        let (started, running) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let task = runtime.spawn(async move {
            started.send(()).unwrap();
            wait.recv_timeout(LIMIT).unwrap();
        });
        running.recv_timeout(LIMIT).unwrap();
        others.push((release, task));
    }
    let result = runtime.block_on(runtime.spawn(async move { test() }));
    for (release, task) in others {
        release.send(()).unwrap();
        runtime.block_on(task).unwrap();
    }
    assert_eq!(result.unwrap().name(), Some("blocked-lookout"));
}

// Timestamp on the delivering thread. A peer's connect brackets when the kernel becomes ready.
fn delivery(workers: usize, kind: &str, wake: Instant, earliest: Instant, latest: Instant) {
    if std::env::var_os("RITSU_LOOKOUT_SCREEN").is_some() {
        let lower = wake.saturating_duration_since(latest).as_nanos();
        let upper = wake.saturating_duration_since(earliest).as_nanos();
        println!("lookout-delivery {workers} {kind} {lower} {upper}");
    }
}

macro_rules! cases {
    ($name:ident, $workers:expr) => {
        mod $name {
            use super::*;

            #[test]
            fn the_lookout_delivers_a_blocked_workers_timer() {
                served($workers, || {
                    let mut timer: Option<Sleep> = None;
                    let mut due = None;
                    let delay = Duration::from_millis(20);
                    let timer = std::future::poll_fn(|cx| {
                        if let Some(timer) = &mut timer {
                            return std::pin::Pin::new(timer).poll(cx);
                        }
                        loop {
                            let earliest = Instant::now() + delay;
                            let mut next = sleep(delay);
                            let latest = Instant::now() + delay;
                            if std::pin::Pin::new(&mut next).poll(cx).is_pending() {
                                due = Some((earliest, latest));
                                timer = Some(next);
                                return std::task::Poll::Pending;
                            }
                            // Preempted before enrollment. No wake was registered yet.
                        }
                    });
                    let (_, (thread, wake)) = observed(timer, || {});
                    let (earliest, latest) = due.unwrap();
                    delivery($workers, "timer", wake, earliest, latest);
                    thread
                });
            }

            #[cfg(unix)]
            #[test]
            fn a_foreign_block_on_inside_a_task_makes_progress() {
                served($workers, || {
                    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
                    let address = listener.local_addr().unwrap();
                    let (send, wait) = mpsc::channel();
                    let peer = thread::spawn(move || {
                        wait.recv_timeout(LIMIT).unwrap();
                        let earliest = Instant::now();
                        let socket = TcpStream::connect(address).unwrap();
                        (socket, earliest, Instant::now())
                    });
                    let (socket, (thread, wake)) =
                        observed(listener.accept(), || send.send(()).unwrap());
                    socket.unwrap();
                    let (_socket, earliest, latest) = peer.join().unwrap();
                    delivery($workers, "socket", wake, earliest, latest);
                    thread
                });
            }
        }
    };
}

cases!(one, 1);
cases!(two, 2);
cases!(eight, 8);

#[cfg(feature = "adaptive-lookout")]
#[test]
fn a_sleeper_helps_a_first_blocked_poll_and_a_series() {
    let runtime = builder(2).build().unwrap();
    thread::sleep(Duration::from_millis(100));
    let task = runtime.spawn(async {
        for gap in [0, 1, 3, 6] {
            if gap != 0 {
                sleep(Duration::from_millis(gap)).await;
            }
            let (done, wait) = mpsc::channel();
            ritsu_core_proto::runtime::Spawner::current()
                .unwrap()
                .spawn(async move { done.send(()).unwrap() })
                .detach();
            wait.recv_timeout(LIMIT).expect("the child was not moved");
        }
    });
    runtime.block_on(task).unwrap();
}

// The worker leaving the event queue blocks before it can return to it.
#[cfg(all(unix, feature = "adaptive-lookout"))]
#[test]
fn a_sleeper_takes_over_an_existing_socket() {
    let runtime = builder(2).build().unwrap();
    let (send, wait) = mpsc::channel();
    let task = runtime.spawn(async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        send.send(listener.local_addr().unwrap()).unwrap();
        let _first = listener.accept().await.unwrap();
        foreign_block_on(listener.accept(), || {
            send.send(listener.local_addr().unwrap()).unwrap()
        })
        .0
        .unwrap();
    });
    let address = wait.recv_timeout(LIMIT).unwrap();
    thread::sleep(Duration::from_millis(100));
    let _first = TcpStream::connect(address).unwrap();
    let _second = TcpStream::connect(wait.recv_timeout(LIMIT).unwrap()).unwrap();
    runtime.block_on(task).unwrap();
}

#[cfg(all(unix, feature = "own-event-queues"))]
#[test]
fn a_stopped_socket_owner_gets_help_while_the_other_worker_keeps_polling() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    let runtime = builder(2).build().unwrap();
    let (address, connect) = mpsc::channel();
    let (release, hold) = mpsc::channel();
    let owner = runtime.spawn(async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let start = Instant::now();
        let (socket, _) = foreign_block_on(listener.accept(), || {
            address.send(listener.local_addr().unwrap()).unwrap();
            hold.recv_timeout(LIMIT).unwrap();
        });
        socket.unwrap();
        start.elapsed()
    });
    let connect = connect.recv_timeout(LIMIT).unwrap();
    let polls = Arc::new(AtomicUsize::new(0));
    let spins = polls.clone();
    let (ready, running) = mpsc::channel();
    let peer = runtime.spawn(async move {
        ready.send(()).unwrap();
        loop {
            spins.fetch_add(1, Relaxed);
            ritsu::coop::yield_now().await;
        }
    });
    running.recv_timeout(LIMIT).unwrap();
    let before = polls.load(Relaxed);
    let _client = TcpStream::connect(connect).unwrap();
    // A fast delivery can finish before the peer's next poll; establish its progress explicitly.
    let deadline = Instant::now() + LIMIT;
    while polls.load(Relaxed) == before {
        assert!(Instant::now() < deadline, "the peer stopped polling");
        thread::sleep(Duration::from_millis(1));
    }
    release.send(()).unwrap();
    let waited = runtime.block_on(owner).unwrap();
    assert!(waited < LIMIT);
    assert!(polls.load(Relaxed) > before);
    drop(peer);
}

#[cfg(all(unix, feature = "own-event-queues"))]
#[test]
fn a_movable_child_uses_the_socket_of_its_blocked_parent() {
    let runtime = builder(2).build().unwrap();
    let task = runtime.spawn(async {
        let owner = thread::current().id();
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (done, wait) = mpsc::channel();
        ritsu_core_proto::runtime::Spawner::current()
            .unwrap()
            .spawn(async move {
                assert_ne!(thread::current().id(), owner);
                listener.accept().await.unwrap();
                done.send(()).unwrap();
            })
            .detach();
        wait.recv_timeout(LIMIT).unwrap();
        drop(client);
    });
    runtime.block_on(task).unwrap();
}

/// Shut a runtime down while its only worker waits inside of a poll. The worker is reported and has
/// to end later.
fn left_behind(wait: impl FnOnce(mpsc::Sender<()>) + Send + 'static) {
    let runtime = builder(1).build().unwrap();
    let (started, running) = mpsc::channel();
    let task = runtime.spawn(async move { wait(started) });
    running.recv_timeout(LIMIT).unwrap();
    let left = runtime.shutdown(Duration::ZERO).unwrap_err();
    assert_eq!(left.workers, [0]);
    let (send, end) = mpsc::channel();
    thread::spawn(move || send.send(ritsu_core_proto::runtime::block_on(task)));
    end.recv_timeout(LIMIT * 2).expect("no end").unwrap();
}

#[test]
fn a_worker_left_by_a_shutdown_still_gets_its_timer() {
    left_behind(|started| {
        let time = sleep(Duration::from_millis(200));
        foreign_block_on(time, || started.send(()).unwrap());
    });
}

/// Nobody connects, so only the end can finish the wait.
#[cfg(unix)]
#[test]
fn a_socket_of_a_worker_left_by_a_shutdown_reports_the_end() {
    left_behind(|started| {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let (socket, _) = foreign_block_on(listener.accept(), || started.send(()).unwrap());
        assert!(socket.is_err());
    });
}

#[test]
fn out_of_rest_without_a_worker_watcher_and_drop_inside_the_turn() {
    let runtime = builder(1).watch(None).build().unwrap();
    let spawner = runtime.spawner();
    thread::sleep(Duration::from_millis(100));
    let task = spawner.spawn(async move {
        foreign_block_on(sleep(Duration::from_millis(2)), || {});
        drop(runtime);
    });
    let (send, wait) = mpsc::channel();
    thread::spawn(move || {
        send.send(ritsu_core_proto::runtime::block_on(task))
            .unwrap()
    });
    wait.recv_timeout(LIMIT).unwrap().unwrap();
}

/// A cancelled deadline remembered by a blocked lookout must not silence a new timer.
#[cfg(feature = "adaptive-lookout")]
#[test]
fn a_blocked_alarm_callback_still_lets_later_timers_call_a_sleeper() {
    // With fewer CPUs than workers, `few-cpus` changes how they sleep.
    if thread::available_parallelism().map_or(1, usize::from) < 2 {
        return;
    }
    struct Blocks(mpsc::Sender<bool>, std::sync::Mutex<mpsc::Receiver<()>>);
    impl Wake for Blocks {
        fn wake(self: Arc<Self>) {
            let name = thread::current().name().map(str::to_owned);
            let _ = self.0.send(name.is_some_and(|n| n.ends_with("-lookout")));
            let _ = self.1.lock().unwrap().recv_timeout(LIMIT);
        }
    }
    fn arm(after: Duration, waker: Waker) -> std::pin::Pin<Box<Sleep>> {
        let mut timer = Box::pin(sleep(after));
        assert!(timer
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        timer
    }

    for pending in [true, false] {
        // The shared event queue with the adaptive lookout. Both workers must be
        // busy, so that no event wait covers the first alarm.
        let runtime = Builder::new(2).build().unwrap();
        let (entered, on_lookout) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let blocks = Waker::from(Arc::new(Blocks(entered, std::sync::Mutex::new(gate))));
        let (second, second_fired) = mpsc::channel();
        let (armed, is_armed) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let (other_up, other_is_up) = mpsc::channel();
        let (other_go, other_wait) = mpsc::channel::<()>();
        let other = runtime.spawn(async move {
            other_up.send(()).unwrap();
            let _ = other_wait.recv_timeout(LIMIT);
        });
        other_is_up.recv_timeout(LIMIT).unwrap();
        let first = runtime.spawn(async move {
            let first = arm(Duration::from_millis(50), blocks);
            let next = pending.then(|| {
                arm(
                    Duration::from_millis(100),
                    Waker::from(Arc::new(Flag(second))),
                )
            });
            armed.send((first, next)).unwrap();
            let _ = wait.recv_timeout(LIMIT);
        });
        let timers = is_armed.recv_timeout(LIMIT).unwrap();
        assert!(on_lookout.recv_timeout(LIMIT).unwrap());
        // Cancel the second timer. An event wait for it would take over the
        // coverage; cancelled, no worker waits and the lookout's record stays.
        let (first_timer, next) = timers;
        drop(next);
        go.send(()).unwrap();
        other_go.send(()).unwrap();
        ritsu_core_proto::runtime::block_on(first).unwrap();
        ritsu_core_proto::runtime::block_on(other).unwrap();
        // Let both workers park. There is no source and no timer left.
        thread::sleep(Duration::from_millis(100));

        let (fired, third) = mpsc::channel();
        let (keep, kept) = mpsc::channel();
        let (end, busy) = mpsc::channel::<()>();
        let holder = runtime.spawn(async move {
            keep.send(arm(
                Duration::from_millis(20),
                Waker::from(Arc::new(Flag(fired))),
            ))
            .unwrap();
            // A long turn. Its worker does not look at the clock.
            let _ = busy.recv_timeout(LIMIT);
        });
        let last = kept.recv_timeout(LIMIT).unwrap();
        let seen = third.recv_timeout(Duration::from_secs(1));
        end.send(()).unwrap();
        release.send(()).unwrap();
        ritsu_core_proto::runtime::block_on(holder).unwrap();
        assert!(seen.is_ok(), "pending deadline: {pending}");
        drop((first_timer, last, second_fired));
    }
}

#[test]
fn a_blocked_event_waiter_and_lookout_leave_no_timer_unattended() {
    blocked_pair(false, false, false);
}

#[cfg(unix)]
#[test]
fn a_blocked_event_waiter_and_lookout_leave_no_socket_unattended() {
    blocked_pair(true, false, false);
}

#[test]
fn a_blocked_event_waiter_after_a_remote_wake_hands_off_the_timer() {
    blocked_pair(false, true, false);
}

#[test]
fn shutdown_finishes_after_two_blocked_callbacks_return() {
    blocked_pair(false, false, true);
}

// A0 blocks the lookout. A1 blocks the event waiter, on expiry or a remote wake.
fn blocked_pair(socket: bool, remote: bool, shutdown: bool) {
    if thread::available_parallelism().map_or(1, usize::from) < 2 {
        return;
    }
    struct Blocks(mpsc::Sender<String>, std::sync::Mutex<mpsc::Receiver<()>>);
    impl Wake for Blocks {
        fn wake(self: Arc<Self>) {
            let _ = self
                .0
                .send(thread::current().name().unwrap_or_default().to_owned());
            let _ = self.1.lock().unwrap().recv_timeout(LIMIT);
        }
    }
    struct Signal(mpsc::Sender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }
    fn blocks() -> (Waker, mpsc::Receiver<String>, mpsc::Sender<()>) {
        let (entered, on) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let waker = Waker::from(Arc::new(Blocks(entered, std::sync::Mutex::new(gate))));
        (waker, on, release)
    }
    fn arm(after: Duration, waker: Waker) -> std::pin::Pin<Box<Sleep>> {
        let mut timer = Box::pin(sleep(after));
        assert!(timer
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        timer
    }
    let runtime = Builder::new(2).build().unwrap();
    let (up, is_up) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let other_up = up.clone();
    let (other_go, other_wait) = mpsc::channel::<()>();
    let (a0, on_a0, release_a0) = blocks();
    let (a1, on_a1, release_a1) = blocks();
    let (post, wake) = mpsc::channel();
    let block = a1.clone();
    let other = runtime.spawn(async move {
        other_up.send(()).unwrap();
        let _ = other_wait.recv_timeout(LIMIT);
        if remote {
            let mut post = Some(post);
            std::future::poll_fn(move |cx| {
                if let Some(post) = post.take() {
                    post.send(cx.waker().clone()).unwrap();
                    return std::task::Poll::Pending;
                }
                block.wake_by_ref();
                std::task::Poll::Ready(())
            })
            .await;
        }
    });
    let (fired, t_fired) = mpsc::channel();
    let (keep, kept) = mpsc::channel();
    let (next, arm_next) = mpsc::channel::<()>();
    let first = runtime.spawn(async move {
        let a0 = arm(Duration::from_millis(20), a0);
        up.send(()).unwrap();
        arm_next.recv_timeout(LIMIT).unwrap();
        let a1 = (!remote).then(|| arm(Duration::from_millis(50), a1));
        let signal = Waker::from(Arc::new(Signal(fired)));
        #[cfg(not(unix))]
        let listener = ();
        #[cfg(unix)]
        let listener = socket.then(|| {
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
            let address = listener.local_addr().unwrap();
            let mut accept = Box::pin(async move { listener.accept().await });
            assert!(accept
                .as_mut()
                .poll(&mut Context::from_waker(&signal))
                .is_pending());
            (address, accept)
        });
        let t = (!socket).then(|| arm(Duration::from_millis(250), signal));
        keep.send((a0, a1, t, listener)).unwrap();
        let _ = wait.recv_timeout(LIMIT);
    });
    is_up.recv_timeout(LIMIT).unwrap();
    is_up.recv_timeout(LIMIT).unwrap();
    assert!(on_a0.recv_timeout(LIMIT).unwrap().ends_with("-lookout"));
    next.send(()).unwrap();
    let timers = kept.recv_timeout(LIMIT).unwrap();
    other_go.send(()).unwrap();
    if remote {
        // After two submissions the next remote wake targets worker zero. Park it first.
        let waker = wake.recv_timeout(LIMIT).unwrap();
        thread::sleep(Duration::from_millis(30));
        go.send(()).unwrap();
        thread::sleep(Duration::from_millis(30));
        waker.wake();
    } else {
        go.send(()).unwrap();
    }
    let second = on_a1.recv_timeout(LIMIT).unwrap();
    assert!(!second.ends_with("-lookout"));
    if shutdown {
        let (done, exited) = mpsc::channel();
        let stop = thread::spawn(move || done.send(runtime.shutdown(LIMIT)).unwrap());
        let before_release = exited.recv_timeout(Duration::from_millis(30));
        drop((release_a1, release_a0));
        assert!(matches!(
            before_release,
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(exited.recv_timeout(LIMIT).unwrap().is_ok());
        stop.join().unwrap();
        return;
    }
    #[cfg(unix)]
    let _peer = timers
        .3
        .as_ref()
        .map(|(addr, _)| TcpStream::connect(addr).unwrap());
    let seen = t_fired.recv_timeout(Duration::from_secs(1));
    release_a1.send(()).unwrap();
    release_a0.send(()).unwrap();
    ritsu_core_proto::runtime::block_on(first).unwrap();
    ritsu_core_proto::runtime::block_on(other).unwrap();
    drop(timers);
    assert!(seen.is_ok(), "no delivery while {second} was blocked");
}

// The legacy watch may step in when every worker is busy. This order requires
// the adaptive lookout to own a deadline even while the other worker sleeps.
#[cfg(feature = "adaptive-lookout")]
#[test]
fn a_lookout_that_blocks_second_hands_off_the_timer() {
    if thread::available_parallelism().map_or(1, usize::from) < 2 {
        return;
    }
    struct Blocks(
        u8,
        mpsc::Sender<(u8, bool)>,
        std::sync::Mutex<mpsc::Receiver<()>>,
    );
    impl Wake for Blocks {
        fn wake(self: Arc<Self>) {
            let on_lookout = thread::current()
                .name()
                .is_some_and(|n| n.ends_with("-lookout"));
            let _ = self.1.send((self.0, on_lookout));
            let _ = self.2.lock().unwrap().recv_timeout(LIMIT);
        }
    }
    let blocks = |id, entered: &mpsc::Sender<(u8, bool)>| {
        let (release, gate) = mpsc::channel();
        let blocks = Blocks(id, entered.clone(), std::sync::Mutex::new(gate));
        (Waker::from(Arc::new(blocks)), release)
    };
    for _ in 0..100 {
        let (entered, on) = mpsc::channel();
        let ((a1, release_a1), (a0, release_a0)) = (blocks(1, &entered), blocks(0, &entered));
        let (fired, t_fired) = mpsc::channel();
        // This is the shared event-role protocol, not the owned-queue control.
        let runtime = Builder::new(2).build().unwrap();
        let armed = runtime.spawn(async move {
            let t = Waker::from(Arc::new(Flag(fired)));
            [(50, a1), (53, a0), (250, t)].map(|(ms, waker)| {
                let mut timer = Box::pin(sleep(Duration::from_millis(ms)));
                assert!(timer
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending());
                timer
            })
        });
        let timers = ritsu_core_proto::runtime::block_on(armed).unwrap();
        let first = on.recv_timeout(LIMIT).unwrap();
        let order = (first, on.recv_timeout(Duration::from_millis(100)));
        let seen = (order == ((1, false), Ok((0, true))))
            .then(|| t_fired.recv_timeout(Duration::from_secs(1)));
        drop((release_a1, release_a0, timers));
        if let Some(seen) = seen {
            assert!(
                seen.is_ok(),
                "no delivery while both callbacks were blocked"
            );
            return;
        }
    }
    panic!("the schedule did not happen");
}
