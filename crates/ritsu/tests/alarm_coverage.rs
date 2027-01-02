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

// Audit. Two callbacks block, a third thread is idle, and a timer waits for nobody:
// 1. Both workers are busy. The lookout takes alarm A0 and blocks in its waker.
// 2. A1 (+50 ms, a blocking waker) and T (+100 ms) are armed. Then both workers sleep.
// 3. One waits in the event queue, one on its bell. The queue waiter detaches A1, records T's
//    deadline with the blocked lookout, wakes nobody to wait and blocks in A1's waker.
// 4. Nobody waits in the queue and no patrol runs. The other worker sleeps past T.
#[test]
#[ignore = "audit: T waits as long as both callbacks block, see docs/audit-candidate-3.md"]
fn a_blocked_event_waiter_and_lookout_leave_no_timer_unattended() {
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
    let other = runtime
        .spawn(async move {
            other_up.send(()).unwrap();
            let _ = other_wait.recv_timeout(LIMIT);
        })
        .unwrap();
    let (a0, on_a0, release_a0) = blocks();
    let (a1, on_a1, release_a1) = blocks();
    let (fired, t_fired) = mpsc::channel();
    let (keep, kept) = mpsc::channel();
    let (next, arm_next) = mpsc::channel::<()>();
    let first = runtime
        .spawn(async move {
            let a0 = arm(Duration::from_millis(20), a0);
            up.send(()).unwrap();
            arm_next.recv_timeout(LIMIT).unwrap();
            let a1 = arm(Duration::from_millis(50), a1);
            let t = arm(
                Duration::from_millis(100),
                Waker::from(Arc::new(Signal(fired))),
            );
            keep.send((a0, a1, t)).unwrap();
            let _ = wait.recv_timeout(LIMIT);
        })
        .unwrap();
    is_up.recv_timeout(LIMIT).unwrap();
    is_up.recv_timeout(LIMIT).unwrap();
    assert!(on_a0.recv_timeout(LIMIT).unwrap().ends_with("-lookout"));
    next.send(()).unwrap();
    let timers = kept.recv_timeout(LIMIT).unwrap();
    go.send(()).unwrap();
    other_go.send(()).unwrap();
    let second = on_a1.recv_timeout(LIMIT).unwrap();
    assert!(!second.ends_with("-lookout"));
    let seen = t_fired.recv_timeout(Duration::from_secs(1));
    release_a1.send(()).unwrap();
    release_a0.send(()).unwrap();
    runtime.block_on(first).unwrap();
    runtime.block_on(other).unwrap();
    drop(timers);
    assert!(seen.is_ok(), "T did not fire while {second} was blocked");
}
