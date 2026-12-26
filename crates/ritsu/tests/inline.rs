#![cfg(target_has_atomic = "64")]
use ritsu::{runtime::SpawnErrorKind, Cancelled, LocalExecutor, Runtime};
use std::{
    cell::Cell,
    future::{pending, Future},
    marker::PhantomPinned,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    task::{Context, Poll, Waker},
    thread::{self, ThreadId},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

#[repr(align(128))]
struct Pinned {
    address: Cell<Option<usize>>,
    owner: Cell<Option<ThreadId>>,
    notify: mpsc::Sender<Waker>,
    report: mpsc::Sender<ThreadId>,
    _pin: PhantomPinned,
}
impl Future for Pinned {
    type Output = Box<usize>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let address = std::ptr::from_ref(self.as_ref().get_ref()).addr();
        let owner = thread::current().id();
        if let Some(initial) = self.address.replace(Some(address)) {
            assert_eq!(address, initial);
            assert_eq!(self.owner.get(), Some(owner));
            Poll::Ready(Box::new(42))
        } else {
            self.owner.set(Some(owner));
            self.notify.send(cx.waker().clone()).unwrap();
            Poll::Pending
        }
    }
}
impl Drop for Pinned {
    fn drop(&mut self) {
        assert_eq!(self.address.get(), Some(std::ptr::from_ref(self).addr()));
        assert_eq!(self.owner.get(), Some(thread::current().id()));
        self.report.send(thread::current().id()).unwrap();
    }
}

#[test]
fn stolen_pinned_send_only_payload_survives_remote_wake_and_abort() {
    for start in [
        Runtime::with_inline_tasks,
        Runtime::with_atomic_slots,
        Runtime::with_embedded_wakes,
    ] {
        for abort in [false, true] {
            let rt = start(2, 2).unwrap();
            let pool = rt.spawner();
            let ex = LocalExecutor::new();
            let (unlock, gate) = mpsc::channel();
            let (owner, home) = mpsc::channel();
            let held = pool
                .spawn_on(0, async move {
                    owner.send(thread::current().id()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                })
                .unwrap();
            let source = home.recv_timeout(LIMIT).unwrap();
            let (notify, started) = mpsc::channel();
            let (report, dropped) = mpsc::channel();
            let task = pool
                .spawn_preferred(
                    0,
                    Pinned {
                        address: Cell::new(None),
                        owner: Cell::new(None),
                        notify,
                        report,
                        _pin: PhantomPinned,
                    },
                )
                .unwrap();
            let weak = task.abort_handle();
            let wake = started.recv_timeout(LIMIT).unwrap();
            if abort {
                weak.abort()
            } else {
                wake.wake_by_ref()
            }
            let result = ex.run_until(task);
            assert_eq!(
                result,
                if abort {
                    Err(Cancelled.into())
                } else {
                    Ok(Box::new(42))
                }
            );
            assert_ne!(source, dropped.recv_timeout(LIMIT).unwrap());
            unlock.send(()).unwrap();
            ex.run_until(held).unwrap();
            rt.shutdown();
            wake.wake();
            weak.abort();
        }
    }
}

struct Probe(Arc<AtomicUsize>);
impl Drop for Probe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn never_started_and_withdrawn_release_once_without_polling() {
    let rt = Runtime::with_inline_tasks(1, 2).unwrap();
    let ex = LocalExecutor::new();
    let (unlock, gate) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let held = rt
        .spawn(async move {
            tx.send(()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
        })
        .unwrap();
    rx.recv_timeout(LIMIT).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let value = Probe(count.clone());
    let job = rt
        .spawn(async move {
            drop(value);
            panic!("aborted task polled")
        })
        .unwrap();
    assert!(matches!(rt.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Full));
    let abort = job.abort_handle();
    abort.abort();
    unlock.send(()).unwrap();
    ex.run_until(held).unwrap();
    assert_eq!(ex.run_until(job), Err(Cancelled.into()));
    assert_eq!(count.load(Ordering::Relaxed), 1);
    let token = Probe(count.clone());
    let task = rt
        .spawn(async move {
            pending::<()>().await;
            token
        })
        .unwrap();
    let right = task.abort_handle();
    drop(task);
    rt.shutdown();
    abort.abort();
    right.abort();
    assert_eq!(count.load(Ordering::Relaxed), 2);
}

#[test]
fn poll_or_payload_drop_panic_releases_capacity_once() {
    struct BadDrop;
    impl Drop for BadDrop {
        fn drop(&mut self) {
            panic!("drop failed");
        }
    }
    impl Future for BadDrop {
        type Output = usize;
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<usize> {
            Poll::Ready(7)
        }
    }
    let rt = Runtime::with_inline_tasks(1, 1).unwrap();
    let ex = LocalExecutor::new();
    let task = rt.spawn(async { panic!("poll failed") }).unwrap();
    assert!(ex.run_until(task).unwrap_err().is_panic());
    let task = rt.spawn(BadDrop).unwrap();
    assert!(ex.run_until(task).unwrap_err().is_panic());
    assert_eq!(ex.run_until(rt.spawn(async { 3 }).unwrap()), Ok(3));
}

#[test]
fn abort_during_poll_can_lose_to_ready_and_weak_does_not_retain_result() {
    let rt = Runtime::with_inline_tasks(1, 1).unwrap();
    let ex = LocalExecutor::new();
    let (unlock, gate) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let count = Arc::new(AtomicUsize::new(0));
    let value = Probe(count.clone());
    let task = rt
        .spawn(async move {
            tx.send(()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
            value
        })
        .unwrap();
    let weak = task.abort_handle();
    rx.recv_timeout(LIMIT).unwrap();
    weak.abort();
    unlock.send(()).unwrap();
    rt.shutdown();
    assert_eq!(count.load(Ordering::Relaxed), 0);
    drop(ex.run_until(task).unwrap());
    weak.abort();
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[test]
fn cancellation_upgrades_race_strong_release_then_stay_stale_across_reuse() {
    use std::sync::Barrier;
    for (start, compact) in [
        (
            Runtime::with_inline_tasks as fn(usize, usize) -> std::io::Result<Runtime>,
            false,
        ),
        (Runtime::with_atomic_stealing, false),
        (Runtime::with_inline_tasks, true),
        (Runtime::with_atomic_stealing, true),
    ] {
        let rt = start(1, 1).unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let result = Probe(count.clone());
        let sync = Arc::new(Barrier::new(4));
        let gate = sync.clone();
        let (send, ready) = mpsc::channel();
        let mut task = rt
            .spawn(async move {
                send.send(()).unwrap();
                gate.wait();
                result
            })
            .unwrap();
        ready.recv_timeout(LIMIT).unwrap();
        let right = if compact {
            task.compact_abort_handle()
        } else {
            task.abort_handle()
        };
        let ex = LocalExecutor::new();
        thread::scope(|scope| {
            for _ in 0..2 {
                let gate = sync.clone();
                let ticket = right.clone();
                scope.spawn(move || {
                    gate.wait();
                    for _ in 0..16 {
                        ticket.abort();
                    }
                });
            }
            sync.wait();
            drop(ex.run_until(task).unwrap());
            let replacement = rt.spawn(async { 42 }).unwrap();
            right.abort();
            assert_eq!(ex.run_until(replacement), Ok(42));
        });
        rt.shutdown();
        right.abort();
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }
}
