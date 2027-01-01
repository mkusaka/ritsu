use ritsu::{
    future::join_all,
    sim::Clock,
    time::{
        Backoff, ExceedsCapacity, GaveUp, Jitter, Limited, RandomSource, RateLimiter, Retry,
        RetryError, SplitMix64,
    },
    LocalExecutor,
};
use std::{
    cell::{Cell, RefCell},
    future::{pending, ready, Future},
    num::NonZeroU32,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

const fn ns(n: u64) -> Duration {
    Duration::from_nanos(n)
}
const fn count(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}
fn poll<F: Future>(future: &mut Pin<Box<F>>) -> Poll<F::Output> {
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}
fn limiter(clock: &Clock, capacity: u32, period: u64) -> RateLimiter<Clock> {
    RateLimiter::with_clock(clock.clone(), count(capacity), ns(period))
}

#[test]
fn limited_preserves_the_retry_reason_as_an_error() {
    let rate = limiter(&Clock::default(), 1, 10);
    rate.try_acquire(1).unwrap();
    let error: Box<dyn std::error::Error> = rate.try_acquire(1).unwrap_err().into();
    assert_eq!(error.downcast_ref(), Some(&Limited::RetryAfter(ns(10))));
    assert!(error.to_string().contains("10ns"));
    assert_eq!(
        Limited::ExceedsCapacity.to_string(),
        ExceedsCapacity.to_string()
    );
    assert_eq!(
        ExceedsCapacity.to_string(),
        "request exceeds the rate limiter capacity"
    );
    assert_ne!(Limited::Queued.to_string(), error.to_string());
}

#[test]
fn retry_error_exposes_the_last_error_as_its_source() {
    use std::{error::Error, io};

    let error = RetryError {
        reason: GaveUp::Attempts,
        attempts: 1,
        last: Some(io::Error::from(io::ErrorKind::NotFound)),
    };
    let source = error
        .source()
        .and_then(|cause| cause.downcast_ref::<io::Error>());
    assert_eq!(source.map(io::Error::kind), Some(io::ErrorKind::NotFound));
}

#[test]
fn bucket_accrues_whole_tokens_up_to_capacity() {
    let clock = Clock::default();
    let rate = limiter(&clock, 3, 10);
    assert_eq!(rate.try_acquire(4), Err(Limited::ExceedsCapacity));
    assert_eq!(rate.try_acquire(3), Ok(()));
    assert_eq!(rate.try_acquire(1), Err(Limited::RetryAfter(ns(10))));
    clock.advance(15);
    assert_eq!(rate.try_acquire(2), Err(Limited::RetryAfter(ns(5))));
    assert_eq!(rate.try_acquire(1), Ok(()));
    // The half period left over is kept.
    clock.advance(5);
    assert_eq!(rate.try_acquire(1), Ok(()));
    clock.advance(1_000_000);
    assert_eq!(rate.try_acquire(3), Ok(()));
    assert_eq!(rate.try_acquire(1), Err(Limited::RetryAfter(ns(10))));
    assert_eq!(rate.try_acquire(0), Ok(()));
}

#[test]
fn waiters_are_fifo_and_cancellation_takes_nothing() {
    let clock = Clock::default();
    let rate = limiter(&clock, 2, 10);
    rate.try_acquire(2).unwrap();
    let mut large = Box::pin(rate.acquire(2));
    let mut small = Box::pin(rate.acquire(1));
    let mut last = Box::pin(rate.acquire(1));
    assert!(poll(&mut large).is_pending());
    assert!(poll(&mut small).is_pending());
    assert!(poll(&mut last).is_pending());
    clock.advance(10);
    assert!(poll(&mut small).is_pending(), "small must not overtake");
    assert_eq!(rate.try_acquire(1), Err(Limited::Queued));
    drop(large);
    assert_eq!(poll(&mut small), Poll::Ready(Ok(())), "its token remains");
    assert!(poll(&mut last).is_pending());
    clock.advance(9);
    assert!(poll(&mut last).is_pending());
    clock.advance(1);
    assert_eq!(poll(&mut last), Poll::Ready(Ok(())));
    drop((small, last));
    assert_eq!(rate.try_acquire(1), Err(Limited::RetryAfter(ns(10))));
    assert_eq!(
        poll(&mut Box::pin(rate.acquire(3))),
        Poll::Ready(Err(ExceedsCapacity))
    );
}

#[test]
fn concurrent_tasks_respect_the_virtual_rate() {
    let ex = LocalExecutor::new();
    let clock = Clock::default();
    let rate = Rc::new(limiter(&clock, 4, 10));
    let taken = Rc::new(RefCell::new(Vec::new()));
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let (rate, taken, clock) = (rate.clone(), taken.clone(), clock.clone());
            ex.spawn_local(async move {
                rate.acquire(1).await.unwrap();
                taken.borrow_mut().push(clock.now());
            })
        })
        .collect();
    while taken.borrow().len() < 20 {
        while ex.tick() {}
        clock.advance(1);
    }
    ex.run_until(join_all(tasks));
    let expected: Vec<u64> = (0..20u64).map(|i| i.saturating_sub(3) * 10).collect();
    assert_eq!(*taken.borrow(), expected);
}

#[test]
fn the_system_clock_never_runs_early() {
    let period = Duration::from_millis(2);
    let start = Instant::now();
    let rate = RateLimiter::new(count(1), period);
    LocalExecutor::new().run_until(async {
        for _ in 0..4 {
            rate.acquire(1).await.unwrap();
        }
    });
    assert!(start.elapsed() >= 3 * period);
    // Miri reports a timer thread that outlives the process.
    ritsu::internal::shutdown_idle_timer().unwrap();
}

fn retry(clock: &Clock, attempts: u32) -> Retry<Clock> {
    Retry::new(count(attempts), Backoff::exponential(ns(10), ns(25)))
        .jitter(Jitter::None)
        .clock(clock.clone())
}

#[test]
fn attempts_follow_the_backoff() {
    let clock = Clock::default();
    let starts = RefCell::new(Vec::new());
    let mut policy = retry(&clock, 4);
    let mut run = Box::pin(policy.run(|attempt| {
        starts.borrow_mut().push((attempt, clock.now()));
        ready(Err::<(), _>(attempt))
    }));
    for _ in 0..55 {
        assert!(poll(&mut run).is_pending());
        clock.advance(1);
    }
    let error = RetryError {
        reason: GaveUp::Attempts,
        attempts: 4,
        last: Some(3),
    };
    assert_eq!(error.to_string(), "attempts exhausted after 4 attempts: 3");
    assert_eq!(poll(&mut run), Poll::Ready(Err(error)));
    assert_eq!(*starts.borrow(), [(0, 0), (1, 10), (2, 30), (3, 55)]);
}

#[test]
fn success_and_predicate_stop_at_once() {
    let clock = Clock::default();
    let result = poll(&mut Box::pin(
        retry(&clock, 9).run(|_| ready(Ok::<_, ()>("done"))),
    ));
    assert_eq!(result, Poll::Ready(Ok("done")));
    let mut policy = retry(&clock, 9);
    let mut run = Box::pin(policy.run_if(
        |error| *error != "fatal",
        |attempt| ready(Err::<(), _>(["busy", "fatal"][attempt as usize])),
    ));
    assert!(poll(&mut run).is_pending());
    clock.advance(10);
    let error = RetryError {
        reason: GaveUp::NotRetryable,
        attempts: 2,
        last: Some("fatal"),
    };
    assert_eq!(poll(&mut run), Poll::Ready(Err(error)));
}

#[test]
fn deadlines_cut_attempts_and_skip_useless_delays() {
    struct Note<'a>(&'a Cell<bool>);
    impl Drop for Note<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let clock = Clock::default();
    let dropped = Cell::new(false);
    let mut policy = retry(&clock, 9).deadline(ns(20));
    let mut run = Box::pin(policy.run(|attempt| {
        let note = Note(&dropped);
        async move {
            if attempt == 1 {
                let _note = note;
                pending::<()>().await;
            }
            Err::<(), _>("busy")
        }
    }));
    assert!(poll(&mut run).is_pending());
    clock.advance(10);
    dropped.set(false);
    assert!(poll(&mut run).is_pending());
    clock.advance(9);
    assert!(poll(&mut run).is_pending());
    assert!(!dropped.get());
    clock.advance(1);
    let error = RetryError {
        reason: GaveUp::Deadline,
        attempts: 2,
        last: Some("busy"),
    };
    assert_eq!(poll(&mut run), Poll::Ready(Err(error)));
    assert!(dropped.get());
    drop(run);
    // The second delay would end after the deadline, so it never starts.
    let mut policy = retry(&clock, 9).deadline(ns(30));
    let mut run = Box::pin(policy.run(|_| ready(Err::<(), _>("busy"))));
    assert!(poll(&mut run).is_pending());
    clock.advance(10);
    assert_eq!(poll(&mut run), Poll::Ready(Err(error)));
    drop(run);
    let mut policy = retry(&clock, 9).deadline(ns(0));
    let hit = poll(&mut Box::pin(policy.run(|_| ready(Ok::<_, ()>(1)))));
    assert_eq!(hit, Poll::Ready(Ok(1)), "a ready result wins");
    let miss = poll(&mut Box::pin(policy.run(|_| pending::<Result<(), ()>>())));
    assert!(matches!(
        miss,
        Poll::Ready(Err(RetryError { last: None, .. }))
    ));
}

#[test]
fn cancelling_a_retry_drops_the_attempt_and_the_policy_is_reusable() {
    let clock = Clock::default();
    let token = Rc::new(());
    let mut policy = retry(&clock, 3);
    let mut run = Box::pin(policy.run(|_| {
        let held = token.clone();
        async move {
            pending::<()>().await;
            drop(held);
            Ok::<_, ()>(())
        }
    }));
    assert!(poll(&mut run).is_pending());
    assert_eq!(Rc::strong_count(&token), 2);
    drop(run);
    assert_eq!(Rc::strong_count(&token), 1);
    let again = poll(&mut Box::pin(policy.run(|n| ready(Ok::<_, ()>(n)))));
    assert_eq!(again, Poll::Ready(Ok(0)));
}

#[test]
fn immediate_retries_yield_to_peers() {
    let ex = LocalExecutor::new();
    let stop = Rc::new(Cell::new(false));
    let seen = stop.clone();
    let busy = ex.spawn_local(async move {
        Retry::new(NonZeroU32::MAX, Backoff::constant(Duration::ZERO))
            .run(|_| ready(if seen.get() { Ok(()) } else { Err(()) }))
            .await
    });
    let peer = ex.spawn_local(async move { stop.set(true) });
    assert_eq!(ex.run_until(busy), Ok(Ok(())));
    ex.run_until(peer).unwrap();
}

#[test]
fn jitter_covers_its_inclusive_range() {
    let mut low = || 0;
    let mut high = || u64::MAX;
    let delay = ns(101);
    assert_eq!(Jitter::None.apply(delay, &mut low), delay);
    assert_eq!(Jitter::Full.apply(delay, &mut low), ns(0));
    assert_eq!(Jitter::Full.apply(delay, &mut high), delay);
    assert_eq!(Jitter::Equal.apply(delay, &mut low), ns(51));
    assert_eq!(Jitter::Equal.apply(delay, &mut high), delay);
    assert_eq!(Jitter::Full.apply(Duration::MAX, &mut high), ns(u64::MAX));
    assert_eq!(Jitter::Full.apply(Duration::MAX, &mut low), ns(0));
    // Reference output of SplitMix64 with seed zero.
    let mut random = SplitMix64::new(0);
    assert_eq!(random.next_u64(), 0xe220_a839_7b1d_cdaf);
    let mut small = [0; 4];
    for _ in 0..1000 {
        small[Jitter::Full.apply(ns(3), &mut random).as_nanos() as usize] += 1;
    }
    assert!(small.iter().all(|n| *n > 150), "{small:?}");
}

#[test]
fn contention_is_not_reported_as_a_queue() {
    let (threads, calls) = if cfg!(miri) { (2, 50) } else { (4, 20_000) };
    let rate = RateLimiter::new(count(u32::MAX), Duration::from_secs(1));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                for _ in 0..calls {
                    assert_eq!(rate.try_acquire(1), Ok(()));
                }
            });
        }
    });
}

#[test]
fn a_late_waiter_keeps_the_refill_phase() {
    let clock = Clock::default();
    let rate = limiter(&clock, 1, 10);
    rate.try_acquire(1).unwrap();
    let mut first = Box::pin(rate.acquire(1));
    let mut second = Box::pin(rate.acquire(1));
    assert!(poll(&mut first).is_pending());
    assert!(poll(&mut second).is_pending());
    clock.advance(19);
    assert_eq!(poll(&mut first), Poll::Ready(Ok(())));
    assert!(poll(&mut second).is_pending());
    clock.advance(1);
    assert_eq!(poll(&mut second), Poll::Ready(Ok(())));
}

/// An attempt that yields for lack of budget has not shown that it is not ready.
#[test]
fn a_ready_attempt_wins_against_the_deadline_without_budget() {
    LocalExecutor::new().run_until(async {
        let (tx, rx) = ritsu::channel::unbounded();
        tx.try_send(7).unwrap();
        for _ in 0..ritsu::coop::DEFAULT_BUDGET {
            ritsu::coop::checkpoint().await;
        }
        let mut retry = Retry::new(count(1), Backoff::exponential(ns(1), ns(1)))
            .clock(Clock::default())
            .deadline(Duration::ZERO);
        assert_eq!(retry.run(|_| rx.recv()).await, Ok(7));

        // The same for an attempt after the first, when the delay took the last unit.
        for spent in 0..ritsu::coop::DEFAULT_BUDGET {
            ritsu::coop::yield_now().await;
            for _ in 0..spent {
                ritsu::coop::checkpoint().await;
            }
            tx.try_send(7).unwrap();
            let clock = Clock::default();
            let mut retry = Retry::new(count(2), Backoff::exponential(ns(0), ns(0)))
                .clock(clock.clone())
                .deadline(ns(1));
            let last = retry.run(|attempt| {
                let (clock, rx) = (&clock, &rx);
                async move {
                    if attempt == 0 {
                        return Err(());
                    }
                    clock.advance(1);
                    rx.recv().await.map_err(drop)
                }
            });
            assert_eq!(last.await, Ok(7), "after {spent} units");
        }
    });
}

#[test]
fn no_attempt_starts_after_the_deadline() {
    let clock = Clock::default();
    let calls = Cell::new(0);
    let mut policy = retry(&clock, 9).deadline(ns(20));
    let mut run = Box::pin(policy.run(|_| {
        calls.set(calls.get() + 1);
        ready(Err::<(), _>("busy"))
    }));
    assert!(poll(&mut run).is_pending());
    clock.advance(25);
    let error = RetryError {
        reason: GaveUp::Deadline,
        attempts: 1,
        last: Some("busy"),
    };
    assert_eq!(poll(&mut run), Poll::Ready(Err(error)));
    assert_eq!(calls.get(), 1);
}

#[cfg(feature = "test-clock")]
#[test]
fn policies_follow_the_test_clock() {
    use ritsu::time::{now, TestClock};
    let hour = Duration::from_secs(3600);
    let elapsed = TestClock::new().run_until(&LocalExecutor::new(), async {
        let start = now();
        let rate = RateLimiter::new(count(1), hour);
        rate.acquire(1).await.unwrap();
        rate.acquire(1).await.unwrap();
        let result = Retry::new(count(3), Backoff::constant(hour))
            .jitter(Jitter::None)
            .run(|_| ready(Err::<(), _>(())))
            .await;
        assert_eq!(result.unwrap_err().attempts, 3);
        now() - start
    });
    assert_eq!(elapsed, 3 * hour);
}

#[test]
fn overflowed_refill_never_becomes_a_free_token() {
    struct Edge(Cell<Duration>);
    impl ritsu::time::Clock for Edge {
        type Sleep = std::future::Pending<()>;
        fn now(&self) -> Duration {
            self.0.get()
        }
        fn sleep_until(&self, _: Duration) -> Self::Sleep {
            panic!("an unrepresentable deadline must not schedule a timer")
        }
    }
    let clock = Edge(Cell::new(Duration::MAX - ns(1)));
    let rate = RateLimiter::with_clock(&clock, count(1), ns(1));
    rate.try_acquire(1).unwrap();
    assert_eq!(rate.try_acquire(1), Err(Limited::RetryAfter(ns(1))));
    clock.0.set(Duration::MAX);
    rate.try_acquire(1).unwrap();
    let mut wait = Box::pin(rate.acquire(1));
    assert!(poll(&mut wait).is_pending());
    assert_eq!(rate.try_acquire(1), Err(Limited::Queued));
    drop(wait);
    let never = Err(Limited::RetryAfter(Duration::MAX));
    assert_eq!(rate.try_acquire(1), never);

    let wide = RateLimiter::with_clock(&clock, count(2), Duration::MAX);
    wide.try_acquire(2).unwrap();
    assert_eq!(wide.try_acquire(2), never);
}

type Step = Box<dyn FnOnce()>;

/// Runs a step of its own once, after the time is read and before it is used.
#[derive(Clone, Default)]
struct HeldUp {
    clock: ritsu::sim::Clock,
    meanwhile: Rc<RefCell<Option<Step>>>,
}
impl ritsu::time::Clock for HeldUp {
    type Sleep = ritsu::sim::Sleep;
    fn now(&self) -> Duration {
        let now = ritsu::time::Clock::now(&self.clock);
        let meanwhile = self.meanwhile.borrow_mut().take();
        if let Some(run) = meanwhile {
            run();
        }
        now
    }
    fn sleep_until(&self, deadline: Duration) -> Self::Sleep {
        ritsu::time::Clock::sleep_until(&self.clock, deadline)
    }
}

/// A call that is held up after it read the clock is judged by the time that
/// others have seen since. Otherwise the bucket gains the period in between
/// twice. Found by ritsu-check, rate::shuttle, seeds 1338 and 1639.
#[test]
fn a_rate_limiter_does_not_go_back_in_time() {
    for served in [true, false] {
        let clock = HeldUp::default();
        let limiter = Rc::new(RateLimiter::with_clock(clock.clone(), count(1), ns(3)));
        assert_eq!(limiter.try_acquire(1), Ok(()));
        let waiting = limiter.clone();
        let mut waiter = Box::pin(async move { waiting.acquire(1).await });
        assert!(poll(&mut waiter).is_pending());
        clock.clock.advance(9);

        let (other, time) = (limiter.clone(), clock.clock.clone());
        *clock.meanwhile.borrow_mut() = Some(Box::new(move || {
            time.advance(3);
            if served {
                assert_eq!(other.try_acquire(1), Err(Limited::Queued));
                assert!(poll(&mut waiter).is_ready());
            }
            // Otherwise it gives up here, and nobody else has read the time.
            drop(waiter);
        }));
        // It read 9, and goes on at 12 after the waiter.
        assert_eq!(limiter.try_acquire(1), Ok(()));
        // So the only token of a full bucket is gone at 12.
        assert_eq!(limiter.try_acquire(1), Err(Limited::RetryAfter(ns(3))));
    }
}
