use ritsu::{
    sim::Clock,
    time::{Interval, MissedTick},
    LocalExecutor,
};
use std::{
    future::Future,
    num::NonZeroU64,
    task::{Context, Waker},
    time::{Duration, Instant},
};

#[test]
fn virtual_ticks_retain_phase_and_cancel_without_consuming() {
    let ex = LocalExecutor::new();
    for (policy, expected) in [
        (MissedTick::Burst, 15),
        (MissedTick::Skip, 25),
        (MissedTick::Delay, 28),
    ] {
        let clock = Clock::default();
        let mut ticks = clock.interval_at(10, NonZeroU64::new(5).unwrap());
        ticks.set_policy(policy);
        {
            let mut first = std::pin::pin!(ticks.tick());
            assert!(first
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        assert_eq!(ticks.deadline(), Some(10));
        clock.advance(23);
        assert_eq!(ex.run_until(ticks.tick()), Some(10));
        assert_eq!(ticks.deadline(), Some(expected));
        if policy == MissedTick::Burst {
            assert_eq!(ex.run_until(ticks.tick()), Some(15));
            assert_eq!(ex.run_until(ticks.tick()), Some(20));
            assert_eq!(ticks.deadline(), Some(25));
        }
    }
}

#[test]
fn skip_exact_boundary_and_exhaustion() {
    let ex = LocalExecutor::new();
    let clock = Clock::default();
    let mut ticks = clock.interval_at(0, NonZeroU64::new(5).unwrap());
    ticks.set_policy(MissedTick::Skip);
    clock.advance(10);
    assert_eq!(ex.run_until(ticks.tick()), Some(0));
    assert_eq!(ticks.deadline(), Some(15));
    clock.advance(u64::MAX);
    assert_eq!(ex.run_until(ticks.tick()), Some(15));
    assert_eq!(ex.run_until(ticks.tick()), None);
    ticks.reset_at(u64::MAX);
    assert_eq!(ex.run_until(ticks.tick()), Some(u64::MAX));
    assert!(ticks.deadline().is_none());
}

#[test]
fn monotonic_ticks_and_cancellation() {
    assert!(Interval::new(Duration::ZERO).is_err());
    let now = Instant::now();
    let first = now + Duration::from_secs(120);
    let period = Duration::from_millis(1);
    let mut ticks = Interval::at(first, period).unwrap();
    {
        let mut wait = std::pin::pin!(ticks.tick());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(ticks.deadline(), Some(first));
    ticks.reset_at(now);
    let ex = LocalExecutor::new();
    assert_eq!(ex.run_until(ticks.tick()), Some(now));
    assert_eq!(ex.run_until(ticks.tick()), Some(now + period));
    ticks.set_policy(MissedTick::Delay);
    let due = ticks.deadline().unwrap();
    assert_eq!(ex.run_until(ticks.tick()), Some(due));
    assert!(ticks.deadline().unwrap() >= due + period);
}
