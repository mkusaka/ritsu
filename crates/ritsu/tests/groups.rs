use ritsu::sync::{Barrier, CountdownLatch, WaitGroup};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

fn poll<F: Future>(f: Pin<&mut F>) -> Poll<F::Output> {
    f.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn old_round_cannot_join_or_cancel_a_later_barrier() {
    let barrier = Barrier::new(3);
    let mut first = Box::pin(barrier.wait());
    let mut second = std::pin::pin!(barrier.wait());
    assert!(poll(first.as_mut()).is_pending());
    assert!(poll(second.as_mut()).is_pending());
    let Poll::Ready(last) = poll(std::pin::pin!(barrier.wait())) else {
        panic!()
    };
    assert!(last.is_leader());
    let mut next = std::pin::pin!(barrier.wait());
    let mut other = std::pin::pin!(barrier.wait());
    assert!(poll(next.as_mut()).is_pending());
    assert!(poll(other.as_mut()).is_pending());
    drop(first);
    let Poll::Ready(prior) = poll(second.as_mut()) else {
        panic!()
    };
    assert!(!prior.is_leader());
    assert!(poll(next.as_mut()).is_pending());
    let Poll::Ready(leader) = poll(std::pin::pin!(barrier.wait())) else {
        panic!()
    };
    assert!(leader.is_leader());
    assert!(poll(next.as_mut()).is_ready());
    assert!(poll(other.as_mut()).is_ready());
}

#[test]
fn latch_opens_once_and_observer_cancellation_does_not_consume_work() {
    let latch = CountdownLatch::new(2);
    let mut early = std::pin::pin!(latch.wait());
    assert!(poll(early.as_mut()).is_pending());
    assert!(poll(std::pin::pin!(latch.wait())).is_pending());
    assert!(!latch.count_down());
    assert_eq!(latch.remaining(), 1);
    assert!(poll(early.as_mut()).is_pending());
    let remote = latch.clone();
    assert!(std::thread::spawn(move || remote.count_down())
        .join()
        .unwrap());
    assert!(poll(early.as_mut()).is_ready());
    assert!(!latch.count_down());
    assert_eq!(latch.remaining(), 0);
    assert!(poll(std::pin::pin!(latch.wait())).is_ready());
}

#[test]
fn a_zero_crossing_releases_existing_waiters_even_after_refill() {
    let group = WaitGroup::new();
    assert!(poll(std::pin::pin!(group.wait())).is_ready());
    let first = group.worker();
    let second = group.worker();
    let mut active = std::pin::pin!(group.wait());
    assert!(poll(active.as_mut()).is_pending());
    first.done();
    assert!(poll(active.as_mut()).is_pending());
    drop(second);
    let third = group.worker();
    assert!(poll(active.as_mut()).is_ready());
    let mut later = std::pin::pin!(group.wait());
    assert!(poll(later.as_mut()).is_pending());
    assert_eq!(group.remaining(), 1);
    drop(third);
    assert!(poll(later.as_mut()).is_ready());
}

#[test]
fn dropping_a_cancelled_task_returns_its_worker() {
    let group = WaitGroup::new();
    let worker = group.worker();
    let executor = ritsu::LocalExecutor::new();
    let task = executor.spawn_local(async move {
        std::future::pending::<()>().await;
        worker.done();
    });
    assert!(executor.tick());
    task.abort();
    executor.run_until(group.wait());
    assert_eq!(group.remaining(), 0);
}
