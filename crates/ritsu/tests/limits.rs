//! What callers may rely on in `timeout`, `timeout_at` and `unconstrained`.
use ritsu::{
    channel,
    coop::{checkpoint, unconstrained, yield_now, DEFAULT_BUDGET},
    future::race,
    time::{timeout, timeout_at, Elapsed},
    LocalExecutor,
};
use std::{
    future::{pending, poll_fn, ready, Future},
    pin::{pin, Pin},
    rc::Rc,
    sync::{Arc, Mutex},
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

const LONG: Duration = Duration::from_secs(3600);

/// Counts its references. A registered timer holds one more.
struct Quiet;
// Waker::noop() has no references to count.
#[allow(clippy::manual_noop_waker)]
impl Wake for Quiet {
    fn wake(self: Arc<Self>) {}
}

/// Pending for some polls. Records on drop how many wakers existed then.
struct Operation {
    polls: usize,
    waker: Arc<Quiet>,
    dropped: Arc<Mutex<Vec<usize>>>,
}
impl Future for Operation {
    type Output = u8;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u8> {
        if self.polls == 0 {
            return Poll::Ready(7);
        }
        self.polls -= 1;
        Poll::Pending
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        let wakers = Arc::strong_count(&self.waker);
        self.dropped.lock().unwrap().push(wakers);
    }
}

#[test]
fn the_operation_wins_a_tie_and_extreme_limits_work() {
    let mut cx = Context::from_waker(Waker::noop());
    let past = Instant::now();
    assert_eq!(
        pin!(timeout(Duration::ZERO, ready(7))).poll(&mut cx),
        Poll::Ready(Ok(7))
    );
    assert_eq!(
        pin!(timeout_at(past, ready(7))).poll(&mut cx),
        Poll::Ready(Ok(7))
    );
    assert_eq!(
        pin!(timeout(Duration::ZERO, pending::<u8>())).poll(&mut cx),
        Poll::Ready(Err(Elapsed))
    );
    assert_eq!(
        pin!(timeout_at(past, pending::<u8>())).poll(&mut cx),
        Poll::Ready(Err(Elapsed))
    );
    assert_eq!(
        pin!(timeout(Duration::MAX, ready(7))).poll(&mut cx),
        Poll::Ready(Ok(7))
    );
    let mut endless = pin!(timeout(Duration::MAX, pending::<u8>()));
    for _ in 0..3 {
        assert!(endless.as_mut().poll(&mut cx).is_pending());
    }
}

/// An operation that yields for lack of budget has not shown that it is not ready.
#[test]
fn a_ready_operation_wins_also_without_budget() {
    LocalExecutor::new().run_until(async {
        let (tx, rx) = channel::unbounded();
        tx.try_send(7).unwrap();
        for _ in 0..DEFAULT_BUDGET {
            checkpoint().await;
        }
        assert_eq!(timeout(Duration::ZERO, rx.recv()).await, Ok(Ok(7)));
        // The extra turn is the only one, also beside a future that leaves no budget.
        let busy = async {
            for _ in 0..100 * DEFAULT_BUDGET {
                checkpoint().await;
            }
            Ok(())
        };
        let limited = timeout(Duration::ZERO, pending::<()>());
        assert_eq!(race(busy, limited).await, Err(Elapsed));
    });
}

#[test]
fn a_timer_is_registered_only_while_the_operation_waits_and_leaves_first() {
    // The waker, the test and the operation hold one reference each.
    const IDLE: usize = 3;
    let dropped = Arc::new(Mutex::new(Vec::new()));
    let quiet = Arc::new(Quiet);
    let waker = Waker::from(quiet.clone());
    let mut cx = Context::from_waker(&waker);
    let operation = |polls| Operation {
        polls,
        waker: quiet.clone(),
        dropped: dropped.clone(),
    };
    let taken = || std::mem::take(&mut *dropped.lock().unwrap());

    // Ready at once: no registration. Dropped before the wrapper is.
    let mut limited = pin!(timeout(LONG, operation(0)));
    assert_eq!(limited.as_mut().poll(&mut cx), Poll::Ready(Ok(7)));
    assert_eq!(taken(), [IDLE]);

    // Ready later: the timer is withdrawn before the operation is dropped.
    let mut limited = pin!(timeout(LONG, operation(1)));
    assert!(limited.as_mut().poll(&mut cx).is_pending());
    assert_eq!(Arc::strong_count(&quiet), IDLE + 1);
    assert_eq!(limited.as_mut().poll(&mut cx), Poll::Ready(Ok(7)));
    assert_eq!(taken(), [IDLE]);

    // Expired.
    let mut limited = pin!(timeout_at(Instant::now(), operation(9)));
    assert_eq!(limited.as_mut().poll(&mut cx), Poll::Ready(Err(Elapsed)));
    assert_eq!(taken(), [IDLE]);

    // Cancelled while waiting, and before the first poll.
    let mut limited = Box::pin(timeout(LONG, operation(9)));
    assert!(limited.as_mut().poll(&mut cx).is_pending());
    drop(limited);
    drop(timeout(LONG, operation(9)));
    assert_eq!(taken(), [IDLE; 2]);

    let mut free = pin!(unconstrained(operation(0)));
    assert_eq!(free.as_mut().poll(&mut cx), Poll::Ready(7));
    assert_eq!(taken(), [IDLE]);
    assert_eq!(Arc::strong_count(&quiet), 2);
}

/// Method lookup prefers the inherent method, which exists only for Send.
struct Probe<'a, T>(#[allow(dead_code)] &'a T);
impl<T: Send> Probe<'_, T> {
    fn is_send(&self) -> bool {
        true
    }
}
trait Otherwise {
    fn is_send(&self) -> bool {
        false
    }
}
impl<T> Otherwise for Probe<'_, T> {}

#[test]
fn wrappers_are_send_exactly_if_the_operation_is() {
    async fn local() {
        let held = Rc::new(());
        yield_now().await;
        drop(held);
    }
    let local_output = || poll_fn(|_| Poll::Ready(Rc::new(())));
    assert!(!Probe(&local()).is_send());

    assert!(Probe(&timeout(LONG, yield_now())).is_send());
    assert!(Probe(&timeout(LONG, local_output())).is_send());
    assert!(!Probe(&timeout(LONG, local())).is_send());

    let now = Instant::now();
    assert!(Probe(&timeout_at(now, yield_now())).is_send());
    assert!(Probe(&timeout_at(now, local_output())).is_send());
    assert!(!Probe(&timeout_at(now, local())).is_send());

    assert!(Probe(&unconstrained(yield_now())).is_send());
    assert!(Probe(&unconstrained(local_output())).is_send());
    assert!(!Probe(&unconstrained(local())).is_send());
}
