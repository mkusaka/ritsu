//! Admission cases from ritsu/tests/spawn.rs, named for the original schedules.
//! Attempts to take a notified seat now fail with Full. Only its owner can refill.
//! A held Seat lets the test run the release callback synchronously.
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

#[path = "model_tests.rs"]
mod model_tests;

const LIMIT: Duration = Duration::from_secs(if cfg!(miri) { 600 } else { 30 });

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
fn finishing_a_scoped_task_wakes_the_next_runtime_admission() {
    use crate::scope::{Limits, Scope};

    let runtime = Builder::new(1).limit(1).build().unwrap();
    let pool = runtime.spawner();
    let scope = Scope::new(
        pool.clone(),
        Limits {
            tasks: Some(1),
            ..Limits::default()
        },
    );
    let (release, wait) = ritsu::channel::bounded(1);
    let child = scope
        .try_spawn(async move { wait.recv().await.unwrap() })
        .unwrap();
    let mut next = Box::pin(pool.retry_seat());
    let (wake, seen) = mpsc::channel();
    let waker = callback(move || wake.send(()).unwrap());
    assert!(poll(&mut next, &waker).is_pending());
    release.try_send(()).unwrap();
    super::block_on(child).unwrap();
    seen.recv_timeout(LIMIT / 4)
        .expect("runtime seat was not announced");
}

#[test]
fn a_refused_task_drops_its_future_outside_the_worker_lock() {
    struct Probe(Arc<super::Home>, mpsc::Sender<bool>);
    impl Drop for Probe {
        fn drop(&mut self) {
            let home = &self.0;
            let unlocked = home.shared.workers[home.worker].queue.try_lock().is_ok();
            self.1.send(unlocked).unwrap();
        }
    }
    let runtime = Builder::new(1).build().unwrap();
    let pool = runtime.spawner();
    runtime.shutdown(LIMIT).unwrap();
    let home = pool.next_home();
    let (send, seen) = mpsc::channel();
    let probe = Probe(home.clone(), send);
    let refused = pool.start(
        async move { probe },
        home,
        false,
        None,
        false,
        super::Kind::Task,
    );
    assert!(matches!(super::block_on(refused), Err(JoinError::Closed)));
    assert_eq!(seen.try_recv(), Ok(true));
}

#[cfg(all(unix, not(miri)))]
#[test]
fn the_event_role_moves_before_a_callback_can_block() {
    use crate::source::{Io, Side};
    use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
    use std::{io, io::Write, time::Instant};

    let runtime = Builder::new(2).watch(None).build().unwrap();
    let shared = runtime.spawner.shared();
    shared.lookout.stop();
    let (done, blocked) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let first = callback(move || {
        done.send(()).unwrap();
        let _ = gate.recv_timeout(LIMIT);
    });
    let (done, observed) = mpsc::channel();
    let second = callback(move || done.send(()).unwrap());
    let pair = || {
        // Register only read ends: epoll would announce a fresh socket's write side.
        let (read, write) = io::pipe().unwrap();
        fcntl_setfl(&read, fcntl_getfl(&read).unwrap() | OFlags::NONBLOCK).unwrap();
        (Io::new(read), write)
    };
    let mut ends = [pair(), pair()];
    runtime.block_on(async {
        for ((read, _), waker) in ends.iter_mut().zip([first, second]) {
            let result = read.poll_io(&mut Context::from_waker(&waker), Side::Read, None, |_| {
                Err(io::ErrorKind::WouldBlock.into())
            });
            assert!(result.is_pending());
        }
    });
    let started = Instant::now();
    while shared.driver.duty.waiter().is_none()
        || !(0..2).all(|worker| shared.driver.duty.is_parked(worker))
    {
        assert!(started.elapsed() < LIMIT / 4, "workers did not park");
        std::thread::yield_now();
    }
    ends[0].1.write_all(&[1]).unwrap();
    blocked.recv_timeout(LIMIT / 4).unwrap();
    ends[1].1.write_all(&[1]).unwrap();
    let woke = observed.recv_timeout(LIMIT / 4);
    drop(release);
    woke.expect("no worker took the event role");
}

#[test]
fn rejected_grant_first_cannot_pass_an_older_retry() {
    let (_rt, pool, held) = one();
    let mut retry = Box::pin(pool.retry_seat());
    let notice = Count::park(&mut retry);
    let mut grant = pool.wait_for_seat().unwrap();
    let scope = Count::park(&mut grant);
    drop(held);
    assert_eq!((notice.calls(), scope.calls()), (1, 0));
    assert!(pool.try_seat().is_none());
    drop(retry);
    assert_eq!(scope.calls(), 1);
    assert!(pool.try_seat().is_none());
    drop(grant);
    assert!(pool.try_seat().is_some());
}

#[test]
fn rejected_alternation_cannot_let_immediates_starve_b() {
    let (rt, pool, held) = one();
    let mut a = Box::pin(pool.retry_seat());
    let mut b = Box::pin(pool.retry_seat());
    let first = Count::park(&mut a);
    let second = Count::park(&mut b);
    let mut grant = pool.wait_for_seat().unwrap();
    let scope = Count::park(&mut grant);
    drop(held);
    // Follow the rejected schedule if the first grant overtook A.
    if scope.calls() == 1 {
        let mut next = pool.wait_for_seat().unwrap();
        let _ = Count::park(&mut next);
        drop(grant);
        grant = next;
    }
    assert_eq!((first.calls(), second.calls()), (1, 0));
    for _ in 0..64 {
        assert!(pool.try_seat().is_none(), "stole A's permit before poll");
    }
    assert_eq!(rt.block_on(pool.spawn(async {})), Err(JoinError::Full));
    let Poll::Ready(Ok(seat)) = poll(&mut a, Waker::noop()) else {
        panic!("A lost")
    };
    drop(seat);
    assert_eq!((first.calls(), second.calls(), scope.calls()), (1, 1, 0));
    assert!(pool.try_seat().is_none());
    drop(b);
    assert_eq!(scope.calls(), 1);
    drop(grant);
    assert!(pool.try_seat().is_some());
}

#[test]
fn retry_waits_do_not_displace_scope_grants() {
    let (_rt, pool, held) = one();
    let mut grant = pool.wait_for_seat().unwrap();
    let scope = Count::park(&mut grant);
    let mut retry = Box::pin(pool.retry_seat());
    let notice = Count::park(&mut retry);
    drop(held);
    assert_eq!((scope.calls(), notice.calls()), (1, 0));
    assert!(pool.try_seat().is_none());
    drop(grant);
    assert_eq!(notice.calls(), 1);
    assert!(pool.try_seat().is_none());
    drop(retry);
    assert!(pool.try_seat().is_some());
}

// Add a fresh competitor before every return. No later ticket can pass even once.
fn flood(seats: usize, victim_is_retry: bool) {
    let rt = Builder::new(2).limit(seats).build().unwrap();
    let pool = rt.spawner();
    let mut held: Vec<_> = (0..seats).map(|_| pool.try_seat().unwrap()).collect();
    let wait = |retry: bool| {
        let pool = pool.clone();
        async move {
            if retry {
                pool.retry_seat().await
            } else {
                pool.seat().await
            }
        }
    };
    let mut head = Box::pin(wait(victim_is_retry));
    let mut notice = Count::park(&mut head);
    for _ in 0..16 {
        let mut fresh = Box::pin(wait(!victim_is_retry));
        let calls = Count::park(&mut fresh);
        drop(held.pop().unwrap());
        assert_eq!((notice.calls(), calls.calls()), (1, 0));
        assert!(pool.try_seat().is_none());
        let Poll::Ready(Ok(seat)) = poll(&mut head, Waker::noop()) else {
            panic!("lost permit")
        };
        held.push(seat);
        (head, notice) = (fresh, calls);
    }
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
fn cancellation_before_delivery_forwards_once() {
    let room = Arc::new(crate::room::Room::with_batch(1, 1, 1));
    assert!(room.try_take_at(0));
    let mut retry = room.take(1);
    let first = Count::park(&mut retry);
    let mut next = room.take(1);
    let behind = Count::park(&mut next);
    let delivery = room.give_back_at(0);
    assert_eq!(room.used(), 1);
    assert!(!room.try_take_at(0));
    drop(retry);
    assert_eq!((first.calls(), behind.calls()), (0, 1));
    delivery.run();
    assert_eq!((first.calls(), behind.calls()), (1, 1));
    assert!(!room.try_take_at(0));
    assert_eq!(poll(&mut next, Waker::noop()), Poll::Ready(Ok(())));
}

#[test]
fn an_idle_receiver_holds_only_its_own_seat() {
    let rt = Builder::new(1).limit(2).build().unwrap();
    let pool = rt.spawner();
    let a = pool.try_seat().unwrap();
    let b = pool.try_seat().unwrap();
    let mut retry = Box::pin(pool.retry_seat());
    let notice = Count::park(&mut retry);
    drop(a);
    drop(b);
    let spare = pool.try_seat().unwrap();
    assert!(pool.try_seat().is_none());
    let mut next = pool.wait_for_seat().unwrap();
    let grant = Count::park(&mut next);
    assert_eq!((notice.calls(), grant.calls()), (1, 0));
    drop(retry);
    assert_eq!(grant.calls(), 1);
    assert_eq!(poll(&mut next, Waker::noop()), Poll::Ready(Ok(())));
    drop(pool.taken_seat());
    drop(spare);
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
    assert!(poll(&mut first, &a.clone().into()).is_pending());
    drop(held);
    assert!(pool.try_seat().is_none());
    assert!(poll(&mut second, &b.clone().into()).is_pending());
    assert_eq!((a.calls(), b.calls()), (1, 0));
    drop(first);
    assert_eq!((a.calls(), b.calls()), (1, 1));
    assert!(pool.try_seat().is_none());
}

#[test]
fn giving_back_a_seat_defers_the_selected_retry_callback() {
    let (_rt, pool, held) = one();
    let mut retry = Box::pin(pool.retry_seat());
    let bell = Count::park(&mut retry);
    let wake = held.give_back();
    assert_eq!(bell.calls(), 0);
    assert!(pool.try_seat().is_none(), "the returned seat is reserved");
    wake.run();
    assert_eq!(bell.calls(), 1);
    assert!(matches!(
        poll(&mut retry, Waker::noop()),
        Poll::Ready(Ok(_))
    ));
}

#[test]
fn panic_after_claim_cannot_refund_a_live_permit() {
    let (_rt, pool, held) = one();
    let (send, recv) = mpsc::channel();
    on_release(&pool, move |_, seat| {
        send.send(seat).unwrap();
        panic!("already claimed");
    });
    let mut next = Box::pin(pool.retry_seat());
    let calls = Count::park(&mut next);
    drop(held);
    let seat = recv.try_recv().unwrap();
    assert_eq!(calls.calls(), 0);
    assert!(pool.try_seat().is_none());
    drop(seat);
    assert_eq!(calls.calls(), 1);
    assert!(pool.try_seat().is_none());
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

#[test]
fn a_refund_during_waker_replacement_cannot_lose_the_retry() {
    for with_successor in [false, true] {
        let (_rt, pool, held) = one();
        let mut first = Box::pin(pool.retry_seat());
        assert!(poll(&mut first, &Arc::new(Release(Some(held))).into()).is_pending());
        let mut second = with_successor.then(|| Box::pin(pool.retry_seat()));
        let successor = second.as_mut().map(Count::park);
        let calls = Arc::<FailOnce>::default();
        let result = poll(&mut first, &calls.clone().into());
        if let Some(second) = second.as_mut() {
            assert!(result.is_pending());
            assert_eq!(successor.unwrap().calls(), 1);
            assert_eq!(calls.0.load(SeqCst), 1);
            let Poll::Ready(Ok(seat)) = poll(second, Waker::noop()) else {
                panic!("the successor did not receive the refund");
            };
            drop(seat);
            // Only poll after the replacement has been notified again.
            assert_eq!(
                calls.0.load(SeqCst),
                2,
                "refund left the first waiter unregistered"
            );
            assert!(matches!(
                poll(&mut first, Waker::noop()),
                Poll::Ready(Ok(_))
            ));
        } else {
            assert!(
                matches!(result, Poll::Ready(Ok(_))),
                "refund left a dead ticket pending"
            );
            assert_eq!(calls.0.load(SeqCst), 1);
        }
        drop(result);
        assert!(pool.try_seat().is_some());
    }
}

#[derive(Default)]
struct FailOnce(AtomicUsize);
impl Wake for FailOnce {
    fn wake(self: Arc<Self>) {
        assert_ne!(self.0.fetch_add(1, SeqCst), 0, "first delivery failed");
    }
}

#[test]
fn a_release_during_registration_forwards_the_selected_retry() {
    let (rt, pool, held) = one();
    let mut first = wait(&pool, pending::<()>());
    let mut second = wait(&pool, pending::<()>());
    assert!(poll(&mut first, &Arc::new(Release(Some(held))).into()).is_pending());
    let next = Count::park(&mut second);
    let selected = Arc::<Count>::default();
    let Poll::Ready(job) = poll(&mut first, &selected.clone().into()) else {
        panic!("replacement did not take the seat");
    };
    assert_eq!((selected.calls(), next.calls()), (1, 0));
    assert!(poll(&mut second, Waker::noop()).is_pending());
    job.abort();
    assert_eq!(rt.block_on(job), Err(JoinError::Cancelled));
}

// Refill inside wake as in the public cases. Only the notified future may do it.
fn on_release(pool: &Spawner, run: impl FnOnce(Spawner, Seat) + Send + 'static) {
    let owner = pool.clone();
    let mut waiter = Box::pin(async move { owner.retry_seat().await });
    let wake = Arc::new(Callback(Mutex::new(None)));
    assert!(poll(&mut waiter, &wake.clone().into()).is_pending());
    let pool = pool.clone();
    *wake.0.lock().unwrap() = Some(Box::new(move || {
        assert!(pool.try_seat().is_none());
        let Poll::Ready(Ok(seat)) = poll(&mut waiter, Waker::noop()) else {
            panic!("lost refill")
        };
        run(pool, seat);
    }));
}

#[test]
fn a_release_callback_can_refill_the_lane_after_the_old_join_settled() {
    let (rt, pool, held) = one();
    let mut old = pool.spawn_seated(pending::<()>(), None, held);
    let abort = old.abort_handle();
    let parent = Count::park(&mut old);
    let (send, recv) = mpsc::channel();
    on_release(&pool, move |pool, seat| {
        let output = poll(&mut old, Waker::noop());
        send.send((output, pool.spawn_seated(async { 41 }, None, seat)))
            .unwrap();
    });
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
        on_release(&pool, move |pool, seat| {
            let next = pool.spawn_seated(
                async move {
                    entered.send(()).unwrap();
                    pending::<()>().await
                },
                None,
                seat,
            );
            inside.wake_by_ref();
            inside.wake();
            if during_refill {
                old.abort();
            }
            send.send((poll(&mut old, Waker::noop()), next)).unwrap();
        });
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
            on_release(&pool, move |pool, seat| {
                let next = pool.spawn_seated(async { 19 }, None, seat);
                old.abort();
                stale.wake();
                send.send(((observe != 0).then_some(old), next)).unwrap();
            });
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
            assert!(pool.try_seat().is_none());
            let current = Count::park(&mut second);
            let newcomer = Count::park(&mut late);
            send.send((keep.then_some(second), current, late, newcomer))
                .unwrap();
            panic!("after reentry");
        }));
        drop(held);
        let (retained, current, _late, newcomer) = recv.try_recv().unwrap();
        assert_eq!((stale.calls(), Arc::strong_count(&stale)), (0, 1));
        assert_eq!(
            (current.calls(), newcomer.calls()),
            (usize::from(keep), usize::from(!keep))
        );
        drop(retained);
        assert_eq!(newcomer.calls(), 1);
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
    let mut originals = Vec::new();
    for id in 0..count {
        let mut task = wait(&pool, pending::<()>());
        let start = Arc::new(Callback(Mutex::new(None)));
        assert!(poll(&mut task, &start.clone().into()).is_pending());
        originals.push(task);
        let report = send.clone();
        let owner = pool.clone();
        *start.0.lock().unwrap() = Some(Box::new(move || {
            assert!(owner.try_seat().is_none());
            // Reenter with a new request: the selected ticket cannot lose and rearm.
            let mut replacement = wait(&owner, pending::<()>());
            let current = Count::park(&mut replacement);
            report.send((id, replacement, current)).unwrap();
            panic!("rearmed");
        }));
    }
    let mut last = wait(&pool, pending::<()>());
    let parent = Count::park(&mut last);
    drop(held);
    assert_eq!(parent.calls(), 1);
    // Poll the very same failed tickets. They must now wait behind the
    // requests made inside the callbacks, not recover their old positions.
    let notices: Vec<_> = originals.iter_mut().map(Count::park).collect();
    assert!(pool.try_seat().is_none());
    let mut rearmed = Vec::new();
    for expected in 0..count {
        let (id, task, current) = recv.try_recv().unwrap();
        assert_eq!((id, current.calls()), (expected, 0));
        rearmed.push((task, current));
    }
    drop(last);
    for (task, current) in rearmed {
        assert_eq!(current.calls(), 1);
        assert!(notices.iter().all(|n| n.calls() == 0));
        drop(task);
    }
    for (task, notice) in originals.into_iter().zip(notices) {
        assert_eq!(notice.calls(), 1);
        drop(task);
    }
    assert!(pool.try_seat().is_some());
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
    assert_eq!(rt.block_on(replacement), Err(JoinError::Full));
    assert_eq!((group.len(), successor.calls()), (1, 1));
    assert_eq!(Arc::strong_count(&marker), 2);
    assert_eq!((selected.calls(), successor.calls()), (1, 1));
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

/// The observer of the scope can hold the last old waker, after the line has decided to wait.
#[test]
fn a_scope_observer_cannot_strand_the_admission_during_waker_replacement() {
    use crate::scope::{Limits, Scope};
    for successors in [0, 1, 2] {
        let (_rt, pool, held) = one();
        let limits = Limits {
            tasks: Some(1),
            ..Limits::default()
        };
        let scope = Scope::new(pool.clone(), limits);
        let mut first = Box::pin(scope.reserve());
        assert!(poll(&mut first, &Arc::new(Release(Some(held))).into()).is_pending());
        let mut behind = Vec::new();
        for _ in 0..successors {
            let owner = pool.clone();
            let mut next = Box::pin(async move { owner.retry_seat().await });
            let calls = Count::park(&mut next);
            behind.push((next, calls));
        }
        let replacement = Arc::<FailOnce>::default();
        let polled = poll(&mut first, &replacement.clone().into());
        assert_eq!(
            replacement.0.load(SeqCst),
            1,
            "the delivery fails in this poll"
        );
        if successors == 0 {
            // Nobody else wanted the refunded seat.
            assert!(matches!(polled, Poll::Ready(Ok(_))));
            continue;
        }
        assert!(polled.is_pending());
        for (next, calls) in &mut behind {
            assert_eq!(calls.calls(), 1);
            let Poll::Ready(Ok(seat)) = poll(next, Waker::noop()) else {
                panic!("the successor has no seat");
            };
            drop(seat);
        }
        assert_eq!(
            replacement.0.load(SeqCst),
            2,
            "the admission joined the line again"
        );
        assert!(matches!(
            poll(&mut first, Waker::noop()),
            Poll::Ready(Ok(_))
        ));
    }
}
