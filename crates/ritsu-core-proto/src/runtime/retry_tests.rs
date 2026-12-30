//! Public admission regressions from ritsu/tests/spawn.rs. A held Seat lets the
//! test run the release callback synchronously, without guessing when it ran.
use super::{Builder, Runtime, Seat, Spawner};
use crate::task::{Handle, JoinError};
use std::{
    future::{pending, poll_fn, Future},
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(30);

fn one() -> (Runtime, Spawner, Seat) {
    let rt = Builder::new(1).limit(1).build().unwrap();
    let pool = rt.spawner();
    let held = pool.try_seat().unwrap();
    (rt, pool, held)
}

// Like the adapter, keep the body unpolled until the retry actually succeeds.
#[expect(
    clippy::async_yields_async,
    reason = "admission returns the unjoined handle"
)]
fn wait<F>(pool: &Spawner, body: F) -> Pin<Box<impl Future<Output = Handle<F::Output>>>>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let pool = pool.clone();
    Box::pin(async move {
        let seat = pool.retry_seat().await.unwrap();
        pool.spawn_seated(body, None, seat)
    })
}

fn poll<F: Future + Unpin>(f: &mut F, w: &Waker) -> Poll<F::Output> {
    Pin::new(f).poll(&mut Context::from_waker(w))
}

#[derive(Default)]
struct Count(AtomicUsize);
impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, SeqCst);
    }
}
impl Count {
    fn park(f: &mut (impl Future + Unpin)) -> Arc<Self> {
        let parent = Arc::<Self>::default();
        assert!(poll(f, &parent.clone().into()).is_pending());
        parent
    }
    fn calls(&self) -> usize {
        self.0.load(SeqCst)
    }
}

struct Callback(Mutex<Option<Box<dyn FnOnce() + Send>>>);
impl Wake for Callback {
    fn wake(self: Arc<Self>) {
        let run = self.0.lock().unwrap().take().unwrap();
        run();
    }
}
fn callback(run: impl FnOnce() + Send + 'static) -> Waker {
    Arc::new(Callback(Mutex::new(Some(Box::new(run))))).into()
}

#[test]
fn retry_waits_do_not_displace_scope_grants() {
    let (_rt, pool, held) = one();
    let mut retry = Box::pin(pool.retry_seat());
    let notice = Count::park(&mut retry);
    let mut grant = Box::pin(pool.wait_for_seat().unwrap());
    let scope = Count::park(&mut grant);
    drop(held);
    assert_eq!((scope.calls(), notice.calls()), (1, 0));
    assert!(pool.try_seat().is_none());
    drop(grant);
    assert_eq!(notice.calls(), 1);
    assert!(pool.try_seat().is_some());
}

// Refill the other line before *each* return, including in a room with
// several circulating seats. Never rescue a sleeping victim by polling it.
fn flood(seats: usize, victim_is_retry: bool) {
    let room = Arc::new(crate::room::Room::with_batch(seats, 2, 1));
    assert!(room.try_take(seats));
    let wait = |retry: bool| {
        let room = room.clone();
        async move {
            if retry {
                room.retry().await
            } else {
                room.take(1).await
            }
        }
    };
    // Poll inside delivery so the test never races the idle deadline.
    let mut victim = Box::pin(wait(victim_is_retry));
    let wake = Arc::new(Callback(Mutex::new(None)));
    assert!(poll(&mut victim, &wake.clone().into()).is_pending());
    let (send, recv) = mpsc::channel();
    *wake.0.lock().unwrap() = Some(Box::new(move || {
        send.send(poll(&mut victim, Waker::noop())).unwrap();
    }));
    for part in [0, 1] {
        let mut fresh = Box::pin(wait(!victim_is_retry));
        let calls = Count::park(&mut fresh);
        room.give_back_at(part).run();
        if let Ok(result) = recv.try_recv() {
            assert_eq!(calls.calls(), 0);
            assert_eq!(result, Poll::Ready(Ok(())));
            assert_eq!(room.used(), seats);
            return;
        }
        assert_eq!(calls.calls(), 1);
        assert_eq!(poll(&mut fresh, Waker::noop()), Poll::Ready(Ok(())));
    }
    panic!("two overtakes with {seats} seats, retry victim: {victim_is_retry}");
}

#[test]
fn grant_flood_one_seat() {
    flood(1, true);
}
#[test]
fn grant_flood_several_seats() {
    flood(3, true);
}
#[test]
fn retry_flood_one_seat() {
    flood(1, false);
}
#[test]
fn retry_flood_several_seats() {
    flood(3, false);
}

#[test]
fn a_mixed_offer_can_be_stolen_but_a_loser_cannot_pass_the_grant_twice() {
    let room = Arc::new(crate::room::Room::with_batch(1, 1, 1));
    assert!(room.try_take_at(0));
    let mut retry = Box::pin(room.retry());
    let first = Count::park(&mut retry);
    let mut head = room.take(1);
    let granted = Count::park(&mut head);
    let mut next = room.take(1);
    let behind = Count::park(&mut next);
    room.give_back_at(0).run();
    assert_eq!(granted.calls(), 1);
    assert_eq!(poll(&mut head, Waker::noop()), Poll::Ready(Ok(())));
    let delivery = room.give_back_at(0);
    assert_eq!(room.used(), 0);
    assert!(room.try_take_at(0));
    delivery.run();
    assert_eq!((first.calls(), behind.calls()), (1, 0));
    assert!(poll(&mut retry, &first.clone().into()).is_pending());
    room.give_back_at(0).run();
    assert_eq!((first.calls(), behind.calls()), (1, 1));
    drop(next); // Refund of an uncollected grant is another return.
    assert_eq!(first.calls(), 2);
    assert_eq!(poll(&mut retry, Waker::noop()), Poll::Ready(Ok(())));
}

#[test]
fn an_idle_mixed_receiver_cannot_strand_the_last_grant() {
    let (_rt, pool, held) = one();
    let mut retry = Box::pin(pool.retry_seat());
    let notice = Count::park(&mut retry);
    let mut first = pool.wait_for_seat().unwrap();
    let granted = Count::park(&mut first);
    let mut next = pool.wait_for_seat().unwrap();
    let (send, recv) = mpsc::channel();
    assert!(poll(&mut next, &callback(move || send.send(()).unwrap())).is_pending());
    drop(held);
    assert_eq!(granted.calls(), 1);
    drop(first);
    assert_eq!(notice.calls(), 1);
    // No further release, cancellation, or poll can rescue the scope here.
    recv.recv_timeout(LIMIT).unwrap();
    assert!(pool.try_seat().is_none());
    assert_eq!(poll(&mut next, Waker::noop()), Poll::Ready(Ok(())));
    assert!(poll(&mut retry, &notice.clone().into()).is_pending());
    drop(pool.taken_seat());
    assert_eq!(notice.calls(), 2);
    assert!(matches!(
        poll(&mut retry, Waker::noop()),
        Poll::Ready(Ok(_))
    ));
}

#[test]
fn retry_refusal_precedes_cancellation_and_wakes_everyone() {
    let (rt, pool, held) = one();
    let mut first = Box::pin(pool.retry_seat());
    let mut second = Box::pin(pool.retry_seat());
    let a = Count::park(&mut first);
    let b = Count::park(&mut second);
    let owner = pool.clone();
    let (send, recv) = mpsc::channel();
    struct OnCancel(Spawner, mpsc::Sender<bool>);
    impl Drop for OnCancel {
        fn drop(&mut self) {
            self.1.send(self.0.is_open()).unwrap();
        }
    }
    let observed = OnCancel(owner, send);
    let _job = pool.spawn_seated(
        async move {
            pending::<()>().await;
            drop(observed);
        },
        None,
        held,
    );
    rt.shutdown(LIMIT).unwrap();
    assert!(!recv.try_recv().unwrap());
    assert_eq!((a.calls(), b.calls()), (1, 1));
    for mut wait in [first, second, Box::pin(pool.retry_seat())] {
        assert!(matches!(
            poll(&mut wait, Waker::noop()),
            Poll::Ready(Err(super::NoRoom::Closed))
        ));
    }
}

#[test]
fn a_failed_attempt_keeps_its_place() {
    let (_rt, pool, held) = one();
    let mut first = wait(&pool, pending::<()>());
    let mut second = wait(&pool, pending::<()>());
    let a = Count::park(&mut first);
    let b = Count::park(&mut second);
    drop(held);
    let competitor = pool.try_seat().expect("a wake reserved the seat");
    assert!(poll(&mut first, &a.clone().into()).is_pending());
    drop(competitor);
    assert_eq!((a.calls(), b.calls()), (2, 0));
}

#[test]
fn panicking_observers_cannot_strand_the_next_waiter() {
    let (rt, pool, held) = one();
    let mut first = wait(&pool, pending::<()>());
    assert!(poll(&mut first, &callback(|| panic!("first"))).is_pending());
    let mut second = wait(&pool, async { 7 });
    let mut third = wait(&pool, pending::<()>());
    let a = Count::park(&mut second);
    let b = Count::park(&mut third);
    drop(held);
    assert_eq!((a.calls(), b.calls()), (1, 0));
    assert_eq!(rt.block_on(rt.block_on(second)), Ok(7));
}

#[test]
fn a_release_during_registration_forwards_the_selected_retry() {
    struct Release(Option<Seat>);
    impl Wake for Release {
        fn wake(self: Arc<Self>) {
            panic!("displaced");
        }
    }
    impl Drop for Release {
        fn drop(&mut self) {
            drop(self.0.take());
        }
    }
    let (rt, pool, held) = one();
    let mut first = wait(&pool, pending::<()>());
    let mut second = wait(&pool, pending::<()>());
    assert!(poll(&mut first, &Arc::new(Release(Some(held))).into()).is_pending());
    let next = Count::park(&mut second);
    let selected = Arc::<Count>::default();
    let Poll::Ready(job) = poll(&mut first, &selected.clone().into()) else {
        panic!("replacement did not take the seat");
    };
    assert_eq!((selected.calls(), next.calls()), (1, 1));
    assert!(poll(&mut second, Waker::noop()).is_pending());
    job.abort();
    assert_eq!(rt.block_on(job), Err(JoinError::Cancelled));
}

#[test]
fn a_release_callback_can_refill_the_lane_after_the_old_join_settled() {
    let (rt, pool, held) = one();
    let mut old = pool.spawn_seated(pending::<()>(), None, held);
    let abort = old.abort_handle();
    let parent = Count::park(&mut old);
    let (send, recv) = mpsc::channel();
    let mut waiter = wait(&pool, pending::<()>());
    let wake = callback(move || {
        let output = poll(&mut old, Waker::noop());
        send.send((output, pool.spawn(async { 41 }))).unwrap();
    });
    assert!(poll(&mut waiter, &wake).is_pending());
    abort.abort();
    let (output, next) = recv.recv_timeout(LIMIT).unwrap();
    assert_eq!(output, Poll::Ready(Err(JoinError::Cancelled)));
    assert_eq!(parent.calls(), 1);
    assert_eq!(rt.block_on(next), Ok(41));
}

#[test]
fn busy_abort_and_stale_wakes_preserve_the_result_and_refilled_inbox() {
    for during_refill in [false, true] {
        let (rt, pool, held) = one();
        let token = Arc::new(());
        let value = token.clone();
        let (start, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let mut old = pool.spawn_seated(
            poll_fn(move |cx| {
                start.send(cx.waker().clone()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
                Poll::Ready(value.clone())
            }),
            None,
            held,
        );
        let stale = running.recv_timeout(LIMIT).unwrap();
        let abort = old.abort_handle();
        let parent = Count::park(&mut old);
        let (send, recv) = mpsc::channel();
        let (entered, active) = mpsc::channel();
        let inside = stale.clone();
        let mut waiter = wait(&pool, pending::<()>());
        let wake = callback(move || {
            let next = pool.spawn(async move {
                entered.send(()).unwrap();
                pending::<()>().await
            });
            inside.wake_by_ref();
            inside.wake();
            if during_refill {
                old.abort();
            }
            send.send((poll(&mut old, Waker::noop()), next)).unwrap();
        });
        assert!(poll(&mut waiter, &wake).is_pending());
        if !during_refill {
            abort.abort();
        }
        release.send(()).unwrap();
        let (Poll::Ready(Ok(value)), next) = recv.recv_timeout(LIMIT).unwrap() else {
            panic!("missing result")
        };
        assert!(Arc::ptr_eq(&token, &value));
        assert_eq!(parent.calls(), 1);
        assert!(!next.is_finished(), "refill rejected");
        active.recv_timeout(LIMIT).unwrap();
        stale.wake_by_ref();
        abort.abort();
        stale.wake();
        assert_eq!(rt.block_on(rt.spawn(async {})), Err(JoinError::Full));
        next.abort();
        assert_eq!(rt.block_on(next), Err(JoinError::Cancelled));
    }
}

#[test]
fn busy_abort_and_stale_wakes_during_failed_cleanup() {
    #[derive(Debug)]
    struct Token(std::cell::Cell<usize>, Arc<AtomicUsize>);
    impl Drop for Token {
        fn drop(&mut self) {
            self.1.fetch_add(self.0.get(), SeqCst);
        }
    }
    struct Cleanup(Arc<AtomicUsize>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            std::panic::panic_any(Token(2.into(), self.0.clone()));
        }
    }
    for (fail, cancel) in [(false, false), (true, false), (false, true)] {
        for observe in 0..3 {
            let (rt, pool, held) = one();
            let (start, running) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let disposed = Arc::<AtomicUsize>::default();
            let cleanup = Cleanup(disposed.clone());
            let mut old = pool.spawn_seated(
                poll_fn(move |cx| {
                    let cleanup = &cleanup;
                    start.send(cx.waker().clone()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                    if cancel {
                        return Poll::Pending;
                    }
                    let token = Token(1.into(), cleanup.0.clone());
                    if fail {
                        std::panic::panic_any(token);
                    }
                    Poll::Ready(token)
                }),
                None,
                held,
            );
            let stale = running.recv_timeout(LIMIT).unwrap();
            if cancel {
                old.abort();
            }
            let parent = Count::park(&mut old);
            let (send, recv) = mpsc::channel();
            let mut waiter = wait(&pool, pending::<()>());
            let wake = callback(move || {
                let next = pool.spawn(async { 19 });
                old.abort();
                stale.wake();
                send.send(((observe != 0).then_some(old), next)).unwrap();
            });
            assert!(poll(&mut waiter, &wake).is_pending());
            release.send(()).unwrap();
            let (old, next) = recv.recv_timeout(LIMIT).unwrap();
            assert_eq!(rt.block_on(next), Ok(19));
            assert_eq!(parent.calls(), 1);
            let total = if cancel { 2 } else { 3 };
            if let Some(old) = old {
                let primary = if fail { 1 } else { 2 };
                assert_eq!(disposed.load(SeqCst), total - primary);
                if observe == 1 {
                    drop(old);
                } else {
                    let cause = rt.block_on(old).unwrap_err().into_panic();
                    let token = cause.downcast::<Token>().unwrap();
                    assert_eq!(token.0.get(), primary);
                }
            }
            assert_eq!(disposed.load(SeqCst), total);
        }
    }
}

#[test]
fn failed_release_observes_the_latest_binding_inside_its_ticket_limit() {
    for keep in [false, true] {
        let (_rt, pool, held) = one();
        let mut first = wait(&pool, pending::<()>());
        let mut second = wait(&pool, pending::<()>());
        let mut late = wait(&pool, pending::<()>());
        let (send, recv) = mpsc::channel();
        let start = Arc::new(Callback(Mutex::new(None)));
        assert!(poll(&mut first, &start.clone().into()).is_pending());
        let stale = Count::park(&mut second);
        *start.0.lock().unwrap() = Some(Box::new(move || {
            let guard = pool.try_seat().expect("refill rejected");
            let current = Count::park(&mut second);
            let newcomer = Count::park(&mut late);
            send.send((guard, keep.then_some(second), current, late, newcomer))
                .unwrap();
            panic!("after reentry");
        }));
        drop(held);
        let (_guard, retained, current, _late, newcomer) = recv.try_recv().unwrap();
        assert_eq!((stale.calls(), Arc::strong_count(&stale)), (0, 1));
        assert_eq!((current.calls(), newcomer.calls()), (usize::from(keep), 0));
        drop(retained);
        assert_eq!(newcomer.calls(), usize::from(keep));
    }
}

#[test]
fn panic_recovery_skips_a_ticket_rearmed_inside_its_own_callback() {
    rearm(1);
}

#[test]
fn failed_release_observes_each_rearmed_ticket_once_in_order() {
    rearm(3);
}

fn rearm(count: usize) {
    let (_rt, pool, held) = one();
    let (send, recv) = mpsc::channel();
    for id in 0..count {
        let mut task = wait(&pool, pending::<()>());
        let start = Arc::new(Callback(Mutex::new(None)));
        assert!(poll(&mut task, &start.clone().into()).is_pending());
        let report = send.clone();
        let owner = pool.clone();
        *start.0.lock().unwrap() = Some(Box::new(move || {
            let guard = (id == 0).then(|| owner.try_seat().expect("refill rejected"));
            let current = Count::park(&mut task);
            report.send((id, guard, task, current)).unwrap();
            panic!("rearmed");
        }));
    }
    let mut last = wait(&pool, pending::<()>());
    let parent = Count::park(&mut last);
    drop(held);
    assert_eq!(parent.calls(), 1);
    let mut rearmed = Vec::new();
    let mut active = None;
    for expected in 0..count {
        let (id, guard, task, current) = recv.try_recv().unwrap();
        assert_eq!(
            (id, guard.is_some(), current.calls()),
            (expected, expected == 0, 0)
        );
        active = active.or(guard);
        rearmed.push((task, current));
    }
    drop(last);
    for (task, current) in rearmed {
        assert_eq!(current.calls(), 1);
        drop(task);
    }
    drop(active);
}

#[test]
fn cancelled_group_admission_can_refill_before_the_forwarded_retry() {
    struct Refill(Spawner, mpsc::Sender<Handle<()>>);
    impl Drop for Refill {
        fn drop(&mut self) {
            self.1.send(self.0.spawn(pending())).unwrap();
        }
    }
    let rt = Builder::new(1).limit(2).build().unwrap();
    let pool = rt.spawner();
    let mut group = rt.group();
    group.spawn(pending::<()>());
    let held = pool.try_seat().unwrap();
    let (send, recv) = mpsc::channel();
    let marker = Arc::new(());
    let token = marker.clone();
    let mut next = wait(&pool, async move { token });
    let refill = Refill(pool.clone(), send);
    let child = wait(&pool, async move {
        drop(refill);
        panic!("cancelled body polled");
    });
    let mut admission = Box::pin(async { group.add(child.await) });
    let selected = Count::park(&mut admission);
    let successor = Count::park(&mut next);
    drop(held);
    assert_eq!((selected.calls(), successor.calls()), (1, 0));
    drop(admission);
    let replacement = recv.try_recv().unwrap();
    assert!(!replacement.is_finished(), "refill rejected");
    assert_eq!((group.len(), successor.calls()), (1, 1));
    assert!(poll(&mut next, &successor.clone().into()).is_pending());
    assert_eq!(Arc::strong_count(&marker), 2);
    replacement.abort();
    assert_eq!(rt.block_on(replacement), Err(JoinError::Cancelled));
    // The join can be observed before the worker delivers the retry.
    let deadline = std::time::Instant::now() + LIMIT;
    while successor.calls() < 2 && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!((selected.calls(), successor.calls()), (1, 2));
    let Poll::Ready(task) = poll(&mut next, Waker::noop()) else {
        panic!("not admitted")
    };
    drop(rt.block_on(task).unwrap());
    assert_eq!(Arc::strong_count(&marker), 1);
    group.abort_all();
    assert_eq!(
        rt.block_on(group.join_next()),
        Some(Err(JoinError::Cancelled))
    );
    assert!(group.is_empty());
}
