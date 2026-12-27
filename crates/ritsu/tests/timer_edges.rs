//! Boundary cases of the process-wide timers. Time limits only bound hangs.
use ritsu::{
    time::{sleep, timeout, Elapsed, Timer},
    LocalExecutor,
};
use std::{
    cell::Cell,
    future::{pending, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{mpsc, Arc},
    task::{Context, Wake, Waker},
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(60);

fn poll(timer: &mut Timer, waker: &Waker) -> bool {
    Pin::new(timer)
        .poll(&mut Context::from_waker(waker))
        .is_ready()
}

struct Notify(mpsc::Sender<usize>, usize);
impl Wake for Notify {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(self.1);
    }
}

#[test]
fn zero_durations_complete_on_the_first_poll() {
    let mut timer = Timer::after(Duration::ZERO);
    assert!(poll(&mut timer, Waker::noop()));
    timer.set_after(Duration::ZERO);
    assert!(poll(&mut timer, Waker::noop()));
    let ex = LocalExecutor::new();
    assert_eq!(
        ex.run_until(timeout(Duration::ZERO, pending::<()>())),
        Err(Elapsed)
    );
}

#[test]
fn repeated_zero_sleeps_let_other_tasks_run() {
    let ex = LocalExecutor::new();
    let ran = std::rc::Rc::new(Cell::new(false));
    let seen = ran.clone();
    let peer = ex.spawn_local(async move { ran.set(true) });
    let turns = ex.run_until(async {
        for turn in 0..100_000 {
            if seen.get() {
                return Some(turn);
            }
            sleep(Duration::ZERO).await;
        }
        None
    });
    assert!(turns.is_some(), "zero sleeps starved a runnable task");
    assert!(ex.run_until(peer).is_ok());
}

#[test]
fn the_farthest_deadline_neither_fires_nor_delays_others() {
    // Find the last representable whole second.
    let now = Instant::now();
    let mut far = Duration::ZERO;
    for bit in (0..64).rev() {
        let next = far + Duration::from_secs(1 << bit);
        if now.checked_add(next).is_some() {
            far = next;
        }
    }
    let (tx, rx) = mpsc::channel();
    let waker = |i| Waker::from(Arc::new(Notify(tx.clone(), i)));
    let mut last = Timer::at(now + far);
    let mut never = Timer::after(Duration::MAX);
    assert!(!poll(&mut last, &waker(0)));
    assert!(!poll(&mut never, &waker(1)));
    // Give the timer thread a chance to wait for the far deadline first.
    std::thread::sleep(Duration::from_millis(5));
    let mut near = Timer::after(Duration::from_millis(5));
    if !poll(&mut near, &waker(2)) {
        assert_eq!(rx.recv_timeout(LIMIT), Ok(2));
        assert!(poll(&mut near, Waker::noop()));
    }
    drop((last, never));
    assert!(rx.try_recv().is_err());
}

#[test]
fn simultaneous_expiry_survives_panics_and_cancellation() {
    struct Hostile;
    impl Wake for Hostile {
        fn wake(self: Arc<Self>) {
            std::panic::resume_unwind(Box::new("hostile waker"))
        }
    }
    let count = if cfg!(miri) { 24 } else { 6_000 };
    let (tx, rx) = mpsc::channel();
    let hostile = Waker::from(Arc::new(Hostile));
    let due = Instant::now() + Duration::from_millis(50);
    let mut kept = Vec::new();
    let mut cancelled = Vec::new();
    let mut expected = 0;
    for i in 0..count {
        let mut timer = Timer::at(due);
        let ready = match i % 3 {
            0 => poll(&mut timer, &hostile),
            1 => poll(&mut timer, &Waker::from(Arc::new(Notify(tx.clone(), i)))),
            _ => poll(&mut timer, Waker::noop()),
        };
        if i % 3 == 2 {
            cancelled.push(timer);
        } else {
            expected += usize::from(!ready && i % 3 == 1);
            kept.push((timer, ready));
        }
    }
    // Overlap cancellation with the drain.
    std::thread::sleep(due.saturating_duration_since(Instant::now()));
    drop(cancelled);
    let mut last = None;
    for _ in 0..expected {
        let i = rx.recv_timeout(LIMIT).unwrap();
        assert!(last < Some(i), "equal deadlines fire in registration order");
        last = Some(i);
    }
    for (mut timer, ready) in kept {
        assert!(ready || poll(&mut timer, Waker::noop()));
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn replacing_a_hostile_waker_keeps_the_original_panic() {
    struct Hostile;
    impl Wake for Hostile {
        fn wake(self: Arc<Self>) {
            drop(self)
        }
    }
    impl Drop for Hostile {
        fn drop(&mut self) {
            panic!("observer retired")
        }
    }
    struct PollOnDrop(Timer);
    impl Drop for PollOnDrop {
        fn drop(&mut self) {
            assert!(!poll(&mut self.0, Waker::noop()));
        }
    }
    let failure = catch_unwind(AssertUnwindSafe(|| {
        let mut guard = PollOnDrop(Timer::after(Duration::from_secs(3600)));
        assert!(!poll(&mut guard.0, &Waker::from(Arc::new(Hostile))));
        panic!("primary")
    }))
    .unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"primary"));
}
