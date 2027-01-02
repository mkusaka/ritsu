use ritsu::{time::Timer, Runtime};
use std::{
    future::Future,
    sync::{mpsc, Arc},
    task::{Context, Wake, Waker},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

struct Flag(mpsc::Sender<()>);
impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(());
    }
}

/// A cancelled deadline remembered by a blocked lookout must not silence a new timer.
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
    fn arm(after: Duration, waker: Waker) -> std::pin::Pin<Box<Timer>> {
        let mut timer = Box::pin(Timer::after(after));
        assert!(timer
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        timer
    }

    for pending in [true, false] {
        // The shared event queue with the adaptive lookout. Both workers must be
        // busy, so that no event wait covers the first alarm.
        let runtime = Runtime::builder().workers(2).build().unwrap();
        let (entered, on_lookout) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let blocks = Waker::from(Arc::new(Blocks(entered, std::sync::Mutex::new(gate))));
        let (second, second_fired) = mpsc::channel();
        let (armed, is_armed) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let (other_up, other_is_up) = mpsc::channel();
        let (other_go, other_wait) = mpsc::channel::<()>();
        let other = runtime
            .spawn(async move {
                other_up.send(()).unwrap();
                let _ = other_wait.recv_timeout(LIMIT);
            })
            .unwrap();
        other_is_up.recv_timeout(LIMIT).unwrap();
        let first = runtime
            .spawn(async move {
                let first = arm(Duration::from_millis(50), blocks);
                let next = pending.then(|| {
                    arm(
                        Duration::from_millis(100),
                        Waker::from(Arc::new(Flag(second))),
                    )
                });
                armed.send((first, next)).unwrap();
                let _ = wait.recv_timeout(LIMIT);
            })
            .unwrap();
        let timers = is_armed.recv_timeout(LIMIT).unwrap();
        assert!(on_lookout.recv_timeout(LIMIT).unwrap());
        // Cancel the second timer. An event wait for it would take over the
        // coverage; cancelled, no worker waits and the lookout's record stays.
        let (first_timer, next) = timers;
        drop(next);
        go.send(()).unwrap();
        other_go.send(()).unwrap();
        runtime.block_on(first).unwrap();
        runtime.block_on(other).unwrap();
        // Let both workers park. There is no source and no timer left.
        thread::sleep(Duration::from_millis(100));

        let (fired, third) = mpsc::channel();
        let (keep, kept) = mpsc::channel();
        let (end, busy) = mpsc::channel::<()>();
        let holder = runtime
            .spawn(async move {
                keep.send(arm(
                    Duration::from_millis(20),
                    Waker::from(Arc::new(Flag(fired))),
                ))
                .unwrap();
                // A long turn. Its worker does not look at the clock.
                let _ = busy.recv_timeout(LIMIT);
            })
            .unwrap();
        let last = kept.recv_timeout(LIMIT).unwrap();
        let seen = third.recv_timeout(Duration::from_secs(1));
        end.send(()).unwrap();
        release.send(()).unwrap();
        runtime.block_on(holder).unwrap();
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
    fn arm(after: Duration, waker: Waker) -> std::pin::Pin<Box<Timer>> {
        let mut timer = Box::pin(Timer::after(after));
        assert!(timer
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        timer
    }
    let runtime = Runtime::builder().workers(2).build().unwrap();
    let (up, is_up) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let other_up = up.clone();
    let (other_go, other_wait) = mpsc::channel::<()>();
    let (a0, on_a0, release_a0) = blocks();
    let (a1, on_a1, release_a1) = blocks();
    let (post, wake) = mpsc::channel();
    let block = a1.clone();
    let other = runtime
        .spawn(async move {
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
        })
        .unwrap();
    let (fired, t_fired) = mpsc::channel();
    let (keep, kept) = mpsc::channel();
    let (next, arm_next) = mpsc::channel::<()>();
    let first = runtime
        .spawn(async move {
            let a0 = arm(Duration::from_millis(20), a0);
            up.send(()).unwrap();
            arm_next.recv_timeout(LIMIT).unwrap();
            let a1 = (!remote).then(|| arm(Duration::from_millis(50), a1));
            let signal = Waker::from(Arc::new(Signal(fired)));
            let listener = socket.then(|| {
                let listener = ritsu::io::TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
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
        })
        .unwrap();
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
        let stop = thread::spawn(move || done.send(runtime.shutdown_timeout(LIMIT)).unwrap());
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
    let _peer = timers
        .3
        .as_ref()
        .map(|(addr, _)| std::net::TcpStream::connect(addr).unwrap());
    let seen = t_fired.recv_timeout(Duration::from_secs(1));
    release_a1.send(()).unwrap();
    release_a0.send(()).unwrap();
    runtime.block_on(first).unwrap();
    runtime.block_on(other).unwrap();
    drop(timers);
    assert!(seen.is_ok(), "no delivery while {second} was blocked");
}

// Audit. The other order: the event waiter is in its waker before the lookout enters one.
// 1. One task arms A1, A0 3 ms later and T 200 ms later. Both workers go idle.
// 2. The queue waiter takes A1, leaves A0 to the lookout, releases the role and blocks.
// 3. The lookout takes A0 and blocks. The other worker sleeps on its bell.
// Only the call from `lookout_calling` is left to wake that sleeper for T. Retry
// the wrong entry order, but never retry a missed timer once the order was observed.
#[test]
#[cfg(not(miri))]
fn a_lookout_that_blocks_second_hands_off_the_timer() {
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
    let blocks = |entered: &mpsc::Sender<bool>| {
        let (release, gate) = mpsc::channel::<()>();
        let blocks = Blocks(entered.clone(), std::sync::Mutex::new(gate));
        (Waker::from(Arc::new(blocks)), release)
    };
    for _ in 0..100 {
        let (entered, on) = mpsc::channel();
        let ((a1, release_a1), (a0, release_a0)) = (blocks(&entered), blocks(&entered));
        let (fired, t_fired) = mpsc::channel();
        let runtime = Runtime::builder().workers(2).build().unwrap();
        let armed = runtime
            .spawn(async move {
                let now = std::time::Instant::now();
                let t = Waker::from(Arc::new(Flag(fired)));
                [(50, a1), (53, a0), (250, t)].map(|(ms, waker)| {
                    let mut timer = Box::pin(Timer::at(now + Duration::from_millis(ms)));
                    let cx = &mut Context::from_waker(&waker);
                    assert!(timer.as_mut().poll(cx).is_pending());
                    timer
                })
            })
            .unwrap();
        let timers = runtime.block_on(armed).unwrap();
        let first = on.recv_timeout(LIMIT).unwrap();
        let order = (first, on.recv_timeout(Duration::from_millis(100)));
        let seen =
            (order == (false, Ok(true))).then(|| t_fired.recv_timeout(Duration::from_secs(1)));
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
