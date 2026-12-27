use ritsu::{sim::Clock, time::Clock as TimeClock};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
    time::Duration,
};

#[test]
fn absolute_deadlines_past_the_tick_range_stay_pending() {
    let clock = Clock::default();
    let end = Duration::from_nanos(u64::MAX);
    let mut last = TimeClock::sleep_until(&clock, end);
    let mut beyond = TimeClock::sleep_until(&clock, end + Duration::from_nanos(1));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut last).poll(&mut cx).is_pending());
    assert!(Pin::new(&mut beyond).poll(&mut cx).is_pending());
    clock.advance(u64::MAX);
    assert!(Pin::new(&mut last).poll(&mut cx).is_ready());
    assert!(Pin::new(&mut beyond).poll(&mut cx).is_pending());
    assert!(Pin::new(&mut clock.sleep(1)).poll(&mut cx).is_ready());
}

struct Count(AtomicUsize);
impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn cancellation_does_not_wake_or_remove_a_peer_with_the_same_deadline() {
    let clock = Clock::default();
    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let mut first = clock.sleep(3);
    let mut second = clock.sleep(3);
    assert!(Pin::new(&mut first).poll(&mut cx).is_pending());
    assert!(Pin::new(&mut second).poll(&mut cx).is_pending());
    drop(first);
    assert_eq!(count.0.load(Ordering::Relaxed), 0);
    clock.advance(3);
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert!(Pin::new(&mut second).poll(&mut cx).is_ready());
}
