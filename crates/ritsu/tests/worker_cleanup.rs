//! Force transfer before the first poll and control the terminal poll from the test.
#[path = "support/runtimes.rs"]
mod runtimes;
use ritsu::{runtime::SpawnErrorKind, Cancelled, LocalExecutor, Runtime};
use std::{
    future::pending,
    sync::mpsc,
    thread::{self, ThreadId},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum Finish {
    ReadyAfterAbort,
    PendingAfterAbort,
    CleanupAfterAbort,
    AbortThenWithdraw,
    Panic,
    Withdraw,
}

struct Output(mpsc::Sender<ThreadId>);

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.0.send(thread::current().id());
    }
}

/// A task that a second worker takes from a blocked one, which has a place free again at once. Both
/// have a capacity of their own, and what has started stays.
#[cfg(any())] // Used only by the fixed-core witnesses.
fn stolen_poll(finish: Finish) {
    controlled_transfer(runtimes::with_work_stealing(2, 2).unwrap(), finish, true);
}

/// A task on whatever worker is free beside a blocked one.
fn any_poll(finish: Finish) {
    // The blocker fills its queue, so the next submission can still make progress.
    controlled_transfer(runtimes::new(2, 1).unwrap(), finish, false);
}

fn controlled_transfer(rt: Runtime, finish: Finish, stolen: bool) {
    let spawner = rt.spawner();
    let ex = LocalExecutor::new();
    let (hold, gate) = mpsc::channel();
    let (started, owners) = mpsc::channel();
    let home = started.clone();
    let first = async move {
        home.send(thread::current().id()).unwrap();
        gate.recv_timeout(LIMIT).unwrap();
    };
    let blocker = if stolen {
        spawner.spawn_on(0, first).unwrap()
    } else {
        spawner.spawn(first).unwrap()
    };
    let source = owners.recv_timeout(LIMIT).unwrap();
    let fixed = stolen.then(|| spawner.spawn_on(1, pending::<()>()).unwrap());
    let (release, resume) = mpsc::channel();
    let (notify, destroyed) = mpsc::channel();
    let task = if matches!(finish, Finish::CleanupAfterAbort) {
        struct FailCleanup(mpsc::Sender<ThreadId>, bool);
        impl FailCleanup {
            fn output(&mut self) -> Output {
                self.1 = true;
                Output(self.0.clone())
            }
        }
        impl Drop for FailCleanup {
            fn drop(&mut self) {
                if self.1 {
                    panic!("cleanup after Ready");
                }
            }
        }
        let mut payload = FailCleanup(notify, false);
        let body = std::future::poll_fn(move |_| {
            started.send(thread::current().id()).unwrap();
            resume.recv_timeout(LIMIT).unwrap();
            std::task::Poll::Ready(payload.output())
        });
        start_beside(&spawner, stolen, body)
    } else {
        start_beside(&spawner, stolen, async move {
            started.send(thread::current().id()).unwrap();
            resume.recv_timeout(LIMIT).unwrap();
            if matches!(finish, Finish::Panic) {
                panic!("panic after transfer");
            }
            let output = Output(notify);
            if matches!(finish, Finish::PendingAfterAbort) {
                let mut polled = false;
                std::future::poll_fn(|_| {
                    assert!(!polled, "the cancelled body was polled again");
                    polled = true;
                    std::task::Poll::<()>::Pending
                })
                .await;
            }
            output
        })
    };
    let destination = owners.recv_timeout(LIMIT).unwrap();
    assert_ne!(source, destination);
    let queued = stolen.then(|| {
        assert!(matches!(
            spawner.spawn_on(1, async {}),
            Err(e) if e.kind() == SpawnErrorKind::Full
        ));
        // The transfer already freed a source slot, even with the poll blocked.
        spawner
            .spawn_on(0, async { thread::current().id() })
            .unwrap()
    });
    match finish {
        Finish::ReadyAfterAbort => {
            task.abort();
            release.send(()).unwrap();
            drop(ex.run_until(task).unwrap());
            assert_eq!(
                destroyed.recv_timeout(LIMIT).unwrap(),
                thread::current().id()
            );
        }
        Finish::PendingAfterAbort => {
            task.abort();
            task.abort();
            release.send(()).unwrap();
            // No user wake is possible. Abort must supply a cleanup turn
            // while the only destination seat left is still held. A core whose started tasks move
            // can give that turn to another worker.
            let place = destroyed.recv_timeout(LIMIT).unwrap();
            assert!(place == destination || !stolen && place != thread::current().id());
            let error = ex.run_until(task).err().unwrap();
            assert!(error.is_cancelled());
        }
        Finish::CleanupAfterAbort => {
            task.abort();
            release.send(()).unwrap();
            let error = ex.run_until(task).err().unwrap();
            assert_eq!(error.to_string(), "task panicked: cleanup after Ready");
            assert_eq!(destroyed.recv_timeout(LIMIT).unwrap(), destination);
        }
        Finish::Panic => {
            release.send(()).unwrap();
            let error = ex.run_until(task).err().unwrap();
            assert_eq!(error.to_string(), "task panicked: panic after transfer");
        }
        Finish::Withdraw | Finish::AbortThenWithdraw => {
            use std::{
                future::Future,
                pin::Pin,
                sync::{
                    atomic::{AtomicUsize, Ordering},
                    Arc,
                },
                task::{Context, Wake, Waker},
            };
            struct Parent(AtomicUsize);
            impl Wake for Parent {
                fn wake(self: Arc<Self>) {
                    self.0.fetch_add(1, Ordering::SeqCst);
                }
            }
            let parent = Arc::new(Parent(AtomicUsize::new(0)));
            let waker = Waker::from(parent.clone());
            let mut task = task;
            assert!(Pin::new(&mut task)
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            drop(waker);
            assert_eq!(Arc::strong_count(&parent), 2);
            if matches!(finish, Finish::AbortThenWithdraw) {
                task.abort();
            }
            drop(task);
            assert_eq!(Arc::strong_count(&parent), 1);
            release.send(()).unwrap();
            assert_eq!(destroyed.recv_timeout(LIMIT).unwrap(), destination);
            assert_eq!(parent.0.load(Ordering::SeqCst), 0);
        }
    }
    // The worker goes on.
    let next = async { thread::current().id() };
    let next = if stolen {
        spawner.spawn_on(1, next).unwrap()
    } else if matches!(finish, Finish::Withdraw | Finish::AbortThenWithdraw) {
        // Without a join, the destructor can signal before the slot is returned.
        ex.run_until(spawner.spawn_wait(next)).unwrap()
    } else {
        spawner.spawn(next).unwrap()
    };
    assert_eq!(ex.run_until(next), Ok(destination));
    hold.send(()).unwrap();
    ex.run_until(blocker).unwrap();
    if let Some(queued) = queued {
        assert_eq!(ex.run_until(queued), Ok(source));
    }
    rt.shutdown();
    if let Some(fixed) = fixed {
        assert_eq!(ex.run_until(fixed), Err(Cancelled.into()));
    }
}

/// The free worker gets it, also if it is queued at the blocked one.
fn start_beside<F>(
    spawner: &ritsu::runtime::Spawner,
    stolen: bool,
    body: F,
) -> ritsu::runtime::RemoteTask<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    if stolen {
        return spawner.spawn_preferred(0, body).unwrap();
    }
    spawner.spawn(body).unwrap()
}

#[test]
fn an_abort_during_the_last_poll_can_lose_to_ready() {
    any_poll(Finish::ReadyAfterAbort);
}

/// Present core only: see [`stolen_poll`].
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn abort_after_cancel_check_can_lose_to_ready() {
    stolen_poll(Finish::ReadyAfterAbort);
}

#[test]
fn an_abort_during_a_poll_cleans_up_after_pending() {
    any_poll(Finish::PendingAfterAbort);
}

/// Present core only: see [`stolen_poll`].
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn abort_during_a_stolen_poll_cleans_up_after_pending() {
    stolen_poll(Finish::PendingAfterAbort);
}

#[test]
fn a_cleanup_panic_after_an_abort_discards_ready() {
    any_poll(Finish::CleanupAfterAbort);
}

/// Present core only: see [`stolen_poll`].
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn cleanup_panic_after_abort_discards_ready_on_the_destination() {
    stolen_poll(Finish::CleanupAfterAbort);
}

#[test]
fn a_withdrawal_after_an_abort_discards_ready() {
    any_poll(Finish::AbortThenWithdraw);
}

/// Present core only: see [`stolen_poll`].
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn withdrawal_after_abort_discards_ready_on_the_destination() {
    stolen_poll(Finish::AbortThenWithdraw);
}

#[test]
fn a_caught_panic_is_reported_and_the_worker_goes_on() {
    any_poll(Finish::Panic);
}

/// Present core only: see [`stolen_poll`].
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn caught_panic_releases_destination_before_observation() {
    stolen_poll(Finish::Panic);
}

#[test]
fn a_withdrawn_result_is_destroyed_where_it_ran() {
    any_poll(Finish::Withdraw);
}

/// Present core only: see [`stolen_poll`].
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn withdrawn_result_is_destroyed_on_destination() {
    stolen_poll(Finish::Withdraw);
}

mod isolation {
    use super::*;
    use std::{
        future::Future,
        marker::PhantomPinned,
        pin::Pin,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
    };

    fn each(capacity: usize, test: impl Fn(&Runtime)) {
        for start in runtimes::ALL {
            let rt = start(1, capacity).unwrap();
            test(&rt);
            // With a single worker this can only succeed if the original
            // worker survived, drained cleanup and returned its credit.
            let (send, received) = mpsc::channel();
            let next = rt.spawn(async move { send.send(()).unwrap() }).unwrap();
            received.recv_timeout(LIMIT).unwrap();
            LocalExecutor::new().run_until(next).unwrap();
            rt.shutdown();
        }
    }

    struct Bomb(mpsc::Sender<&'static str>);
    impl Drop for Bomb {
        fn drop(&mut self) {
            self.0.send("output").unwrap();
            panic!("faulty output destructor");
        }
    }

    struct Payload(mpsc::Sender<&'static str>, PhantomPinned);
    impl Future for Payload {
        type Output = Bomb;
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Bomb> {
            Poll::Ready(Bomb(self.0.clone()))
        }
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.send("payload").unwrap();
            panic!("faulty pinned destructor");
        }
    }

    #[test]
    fn payload_then_displaced_output_can_unwind_separately() {
        each(1, |rt| {
            let (send, received) = mpsc::channel();
            let task = rt.spawn(Payload(send, PhantomPinned)).unwrap();
            assert_eq!(received.recv_timeout(LIMIT).unwrap(), "payload");
            assert_eq!(received.recv_timeout(LIMIT).unwrap(), "output");
            let error = LocalExecutor::new().run_until(task).err().unwrap();
            assert_eq!(
                error.into_panic().downcast_ref(),
                Some(&"faulty pinned destructor")
            );
            assert!(received.try_recv().is_err());
        });
    }

    #[test]
    fn unpolled_cancellation_destroys_once_and_keeps_worker() {
        each(2, |rt| {
            let (send, received) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let hold = rt
                .spawn(async move { gate.recv_timeout(LIMIT).unwrap() })
                .unwrap();
            let task = rt.spawn(Payload(send, PhantomPinned)).unwrap();
            task.abort();
            release.send(()).unwrap();
            let ex = LocalExecutor::new();
            ex.run_until(hold).unwrap();
            assert_eq!(received.recv_timeout(LIMIT).unwrap(), "payload");
            let error = ex.run_until(task).err().unwrap();
            assert_eq!(
                error.into_panic().downcast_ref(),
                Some(&"faulty pinned destructor")
            );
            assert!(received.try_recv().is_err());
        });
    }

    #[test]
    fn withdrawn_output_can_unwind() {
        each(1, |rt| {
            let (send, received) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let task = rt
                .spawn(async move {
                    send.send("started").unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                    Bomb(send)
                })
                .unwrap();
            assert_eq!(received.recv_timeout(LIMIT).unwrap(), "started");
            drop(task);
            release.send(()).unwrap();
            assert_eq!(received.recv_timeout(LIMIT).unwrap(), "output");
        });
    }

    #[test]
    fn abandoning_multiple_completed_results_isolates_each_drop() {
        each(5, |rt| {
            let (send, received) = mpsc::channel();
            let mut group = rt.group();
            let mut set = rt.join_set();
            // Submit the barrier only after all four polls have begun.
            // The sole worker must resolve the last one before it can
            // start the barrier, regardless of initial admission order.
            let (started, wait) = mpsc::channel();
            let job = || {
                let output = send.clone();
                let started = started.clone();
                async move {
                    started.send(()).unwrap();
                    Bomb(output)
                }
            };
            for _ in 0..2 {
                group.spawn(job()).unwrap();
                set.spawn(job()).unwrap();
            }
            for _ in 0..4 {
                wait.recv_timeout(LIMIT).unwrap();
            }
            let barrier = rt.spawn(async {}).unwrap();
            LocalExecutor::new().run_until(barrier).unwrap();
            assert!(received.try_recv().is_err());
            drop(group);
            drop(set);
            for _ in 0..4 {
                assert_eq!(received.recv_timeout(LIMIT).unwrap(), "output");
            }
            assert!(received.try_recv().is_err());
        });
    }

    struct FaultyDrop(mpsc::Sender<()>);
    impl Wake for FaultyDrop {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
        }
    }
    impl Drop for FaultyDrop {
        fn drop(&mut self) {
            self.0.send(()).unwrap();
            panic!("faulty observer destructor");
        }
    }
    #[test]
    fn displaced_or_withdrawn_parent_can_unwind_without_losing_children() {
        each(3, |rt| {
            let (send, received) = mpsc::channel();
            let mut group = rt.group();
            let mut set = rt.join_set();
            group.spawn(pending::<()>()).unwrap();
            set.spawn(pending::<()>()).unwrap();
            let mut task = rt.spawn(pending::<()>()).unwrap();
            {
                let mut ordered = std::pin::pin!(group.join_next());
                let mut ready = std::pin::pin!(set.join_next());
                let waker = Waker::from(Arc::new(FaultyDrop(send.clone())));
                assert!(Pin::new(&mut task)
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending());
                let a = Waker::from(Arc::new(FaultyDrop(send.clone())));
                let b = Waker::from(Arc::new(FaultyDrop(send.clone())));
                assert!(ordered
                    .as_mut()
                    .poll(&mut Context::from_waker(&a))
                    .is_pending());
                assert!(ready
                    .as_mut()
                    .poll(&mut Context::from_waker(&b))
                    .is_pending());
            }
            assert!(Pin::new(&mut task)
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
            for _ in 0..3 {
                received.recv_timeout(LIMIT).unwrap();
            }
            assert!(received.try_recv().is_err());
            group.abort_all();
            set.abort_all();
            task.abort();
            let ex = LocalExecutor::new();
            assert_eq!(ex.run_until(group.join_next()), Some(Err(Cancelled.into())));
            assert_eq!(
                ex.run_until(set.join_next()).unwrap().1,
                Err(Cancelled.into())
            );
            assert_eq!(ex.run_until(task), Err(Cancelled.into()));
        });
    }

    struct Faulty(mpsc::Sender<()>);
    impl Wake for Faulty {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
            panic!("faulty parent wake");
        }
    }

    #[test]
    fn parent_wake_can_unwind_after_publication() {
        each(1, |rt| {
            let (send, received) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let mut task = rt
                .spawn(async move { gate.recv_timeout(LIMIT).unwrap() })
                .unwrap();
            let waker = Waker::from(Arc::new(Faulty(send)));
            assert!(Pin::new(&mut task)
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            release.send(42).unwrap();
            received.recv_timeout(LIMIT).unwrap();
            assert_eq!(LocalExecutor::new().run_until(task), Ok(42));
        });
    }

    // Destroying the payload reports it, then panics with another payload.
    struct Fault(mpsc::Sender<ThreadId>);
    impl Drop for Fault {
        fn drop(&mut self) {
            self.0.send(thread::current().id()).unwrap();
            std::panic::panic_any(());
        }
    }

    #[test]
    fn hostile_panic_payload_reaches_the_observer_intact() {
        each(1, |rt| {
            let (send, received) = mpsc::channel();
            let task = rt
                .spawn(async move { std::panic::panic_any(Fault(send)) })
                .unwrap();
            let error = LocalExecutor::new().run_until(task).unwrap_err();
            assert!(received.try_recv().is_err());
            let fault = error.into_panic().downcast::<Fault>().unwrap();
            assert!(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(fault))).is_err()
            );
            assert_eq!(received.try_recv().unwrap(), thread::current().id());
        });
    }

    #[test]
    fn abandoned_hostile_panic_payload_is_isolated_on_either_side() {
        // Withdrawn before the panic. The worker disposes of the payload.
        each(1, |rt| {
            let (send, received) = mpsc::channel();
            let (started, wait) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let task = rt
                .spawn(async move {
                    started.send(()).unwrap();
                    gate.recv_timeout(LIMIT).unwrap();
                    std::panic::panic_any(Fault(send))
                })
                .unwrap();
            wait.recv_timeout(LIMIT).unwrap();
            drop(task);
            release.send(()).unwrap();
            assert_ne!(
                received.recv_timeout(LIMIT).unwrap(),
                thread::current().id()
            );
        });
        // Published first. Dropping the handle, group or set disposes of it.
        each(4, |rt| {
            let (send, received) = mpsc::channel();
            let job = || {
                let send = send.clone();
                async move { std::panic::panic_any(Fault(send)) }
            };
            let task: ritsu::runtime::RemoteTask<()> = rt.spawn(job()).unwrap();
            let mut group = rt.group::<()>();
            let mut set = rt.join_set::<()>();
            group.spawn(job()).unwrap();
            set.spawn(job()).unwrap();
            // Admission within one lane is FIFO, so all three are finished.
            let barrier = rt.spawn(async {}).unwrap();
            LocalExecutor::new().run_until(barrier).unwrap();
            assert!(received.try_recv().is_err());
            drop(task);
            drop(group);
            drop(set);
            for _ in 0..3 {
                assert_eq!(received.try_recv().unwrap(), thread::current().id());
            }
        });
    }

    #[test]
    fn cancelling_join_all_isolates_already_collected_payloads() {
        each(4, |rt| {
            let (send, received) = mpsc::channel();
            let (started, wait) = mpsc::channel();
            let mut group = rt.group::<()>();
            let count = 3;
            for _ in 0..count {
                let send = send.clone();
                group
                    .spawn(async move { std::panic::panic_any(Fault(send)) })
                    .unwrap();
            }
            // One FIFO lane. The earlier failures have been published when
            // the final child starts and prevents join_all from returning.
            group
                .spawn(async move {
                    started.send(()).unwrap();
                    std::future::pending().await
                })
                .unwrap();
            wait.recv_timeout(LIMIT).unwrap();
            let mut all = Box::pin(group.join_all());
            assert!(all
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
            assert!(received.try_recv().is_err());
            let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(all)));
            assert!(dropped.is_ok(), "an unobserved join result escaped cleanup");
            for _ in 0..count {
                assert_eq!(
                    received.recv_timeout(LIMIT).unwrap(),
                    thread::current().id()
                );
            }
            assert!(received.try_recv().is_err());
        });
    }

    #[test]
    fn secondary_panic_is_disposed_on_worker_while_first_is_still_owned() {
        struct Twice(mpsc::Sender<ThreadId>, mpsc::Sender<ThreadId>);
        impl Future for Twice {
            type Output = ();
            fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
                std::panic::panic_any(Fault(self.0.clone()));
            }
        }
        impl Drop for Twice {
            fn drop(&mut self) {
                std::panic::panic_any(Fault(self.1.clone()));
            }
        }

        each(1, |rt| {
            let (poll, first) = mpsc::channel();
            let (destroy, second) = mpsc::channel();
            let task = rt.spawn(Twice(poll, destroy)).unwrap();
            let error = LocalExecutor::new().run_until(task).unwrap_err();
            assert_ne!(second.recv_timeout(LIMIT).unwrap(), thread::current().id());
            assert!(first.try_recv().is_err());
            let payload = error.into_panic().downcast::<Fault>().unwrap();
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                drop(payload);
            }))
            .is_err());
            assert_eq!(first.recv_timeout(LIMIT).unwrap(), thread::current().id());
            assert!(first.try_recv().is_err() && second.try_recv().is_err());
        });
    }

    #[test]
    fn first_panic_wins_and_every_collection_reports_it() {
        struct Twice;
        impl Future for Twice {
            type Output = ();
            fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
                panic!("poll")
            }
        }
        impl Drop for Twice {
            fn drop(&mut self) {
                panic!("destructor")
            }
        }
        each(3, |rt| {
            let ex = LocalExecutor::new();
            let mut group = rt.group();
            let mut set = rt.join_set();
            let task = rt.spawn(Twice).unwrap();
            group.spawn(Twice).unwrap();
            set.spawn(Twice).unwrap();
            for error in [
                ex.run_until(task).unwrap_err(),
                ex.run_until(group.join_next()).unwrap().unwrap_err(),
                ex.run_until(set.join_next()).unwrap().1.unwrap_err(),
            ] {
                assert_eq!(error.into_panic().downcast_ref(), Some(&"poll"));
            }
        });
    }

    #[test]
    fn join_error_is_portable_and_describes_its_cause() {
        fn portable<T: std::error::Error + Send + Sync + 'static>(_: &T) {}
        each(1, |rt| {
            let ex = LocalExecutor::new();
            let task = rt.spawn(async { panic!("code {}", 7) }).unwrap();
            let error = ex.run_until(task).unwrap_err();
            portable(&error);
            assert!(error.is_panic() && !error.is_cancelled());
            assert_eq!(error.to_string(), "task panicked: code 7");
            assert_eq!(format!("{error:?}"), "JoinError::Panic(\"code 7\")");
            let task = rt.spawn(async { std::panic::panic_any(7u8) }).unwrap();
            let error = ex.run_until(task).unwrap_err();
            assert_eq!(error.to_string(), "task panicked");
            assert_eq!(error.into_panic().downcast_ref(), Some(&7u8));
            let task = rt.spawn(pending::<()>()).unwrap();
            task.abort();
            let error = ex.run_until(task).unwrap_err();
            assert!(error.is_cancelled() && !error.is_panic());
            assert_eq!(error.to_string(), "task was cancelled");
            assert!(error.try_into_panic().unwrap_err().is_cancelled());
        });
    }
}

#[test]
fn pinned_storage_keeps_its_address_until_drop() {
    poll_and_drop_in_place(false);
}

/// Present core only: the worker that took a task keeps it.
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn stolen_pinned_storage_keeps_its_address_until_drop() {
    poll_and_drop_in_place(true);
}

fn poll_and_drop_in_place(stolen: bool) {
    use std::{
        cell::Cell,
        future::Future,
        marker::PhantomPinned,
        pin::Pin,
        task::{Context, Poll, Waker},
    };

    const POLLS: u8 = 8;

    struct Visit {
        worker: ThreadId,
        address: usize,
        count: u8,
        wake: Option<Waker>,
    }

    #[repr(align(256))]
    struct Probe {
        events: mpsc::Sender<Visit>,
        polls: Cell<u8>,
        ready: bool,
        _pin: PhantomPinned,
    }

    impl Probe {
        fn report(&self, wake: Option<Waker>) {
            let _ = self.events.send(Visit {
                worker: thread::current().id(),
                address: std::ptr::from_ref(self).addr(),
                count: self.polls.get(),
                wake,
            });
        }
    }
    impl Future for Probe {
        type Output = ();

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            self.polls.set(self.polls.get() + 1);
            self.report(Some(cx.waker().clone()));
            if self.ready && self.polls.get() == POLLS {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            self.report(None);
        }
    }

    for ready in [false, true] {
        let start = if stolen {
            runtimes::with_work_stealing
        } else {
            runtimes::new
        };
        let rt = start(2, 2).unwrap();
        let spawner = rt.spawner();
        let block = |id| {
            let (entered, started) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let body = async move {
                entered.send(thread::current().id()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
            };
            let task = if stolen {
                spawner.spawn_on(id, body).unwrap()
            } else {
                spawner.spawn(body).unwrap()
            };
            (task, release, started.recv_timeout(LIMIT).unwrap())
        };
        let (home, resume_home, source) = block(0);
        let away = stolen.then(|| block(1));
        let (events, visits) = mpsc::channel();
        let probe = Probe {
            events,
            polls: Cell::new(0),
            ready,
            _pin: PhantomPinned,
        };
        let task = start_beside(&spawner, stolen, probe);
        let abort = task.abort_handle();
        let owner = away.map(|(away, resume_away, owner)| {
            let full = spawner.spawn_on(0, async {}).unwrap_err();
            assert_eq!(full.kind(), SpawnErrorKind::Full);
            resume_away.send(()).unwrap();
            rt.block_on(away).unwrap();
            owner
        });
        let on_owner = |worker| owner.is_none_or(|owner| owner == worker);

        let first = visits.recv_timeout(LIMIT).unwrap();
        assert_ne!(first.worker, source);
        assert!(on_owner(first.worker));
        assert_eq!(first.address & 255, 0);
        assert_eq!(first.count, 1);
        let mut saved = vec![first.wake.unwrap()];
        for count in 2..=POLLS {
            saved.last().unwrap().wake_by_ref();
            let visit = visits.recv_timeout(LIMIT).unwrap();
            assert!(on_owner(visit.worker));
            assert_eq!(visit.address, first.address);
            assert_eq!(visit.count, count);
            saved.push(visit.wake.unwrap());
        }
        if ready {
            rt.block_on(task).unwrap();
        } else {
            abort.abort();
            assert!(rt.block_on(task).unwrap_err().is_cancelled());
        }

        let last = visits.recv_timeout(LIMIT).unwrap();
        assert!(last.wake.is_none());
        assert!(on_owner(last.worker));
        assert_eq!(last.address, first.address);
        assert_eq!(last.count, POLLS);
        let refill = [(); 2].map(|()| {
            if stolen {
                spawner.spawn_on(1, pending::<()>()).unwrap()
            } else {
                spawner.spawn(pending::<()>()).unwrap()
            }
        });
        for stale in saved {
            stale.wake();
        }
        abort.abort();
        let status = visits.try_recv().err();
        assert_eq!(status, Some(mpsc::TryRecvError::Disconnected));
        // An unrestricted replacement may be queued behind the blocker.
        if !stolen {
            resume_home.send(()).unwrap();
        }
        for replacement in refill {
            replacement.abort();
            assert!(rt.block_on(replacement).unwrap_err().is_cancelled());
        }
        if stolen {
            resume_home.send(()).unwrap();
        }
        rt.block_on(home).unwrap();
    }
}

#[test]
fn dropping_a_group_retires_busy_and_queued_children_once() {
    drop_a_group(false);
}

/// Present core only: queued children are destroyed on the worker that got them.
#[cfg(any())] // Fixed-core witness; see the switch coverage ledger.
#[test]
fn dropping_a_group_retires_both_busy_and_queued_children_on_their_workers() {
    drop_a_group(true);
}

fn drop_a_group(in_place: bool) {
    use std::{
        future::{poll_fn, Future},
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        task::{Context, Poll, Wake, Waker},
    };

    struct Retire(usize, mpsc::Sender<(usize, ThreadId)>);
    impl Drop for Retire {
        fn drop(&mut self) {
            let _ = self.1.send((self.0, thread::current().id()));
            panic!("isolated worker cleanup");
        }
    }
    #[derive(Default)]
    struct Listener(AtomicUsize);
    impl Wake for Listener {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let rt = runtimes::new(2, 2).unwrap();
    let mut group = rt.group();
    let (send, retired) = mpsc::channel();
    let (notice, visits) = mpsc::channel();
    let mut release = Vec::new();
    let mut active = Vec::new();
    for id in 0..2 {
        let (resume, gate) = mpsc::channel();
        release.push(resume);
        let mut token = Some(Retire(id, send.clone()));
        let announce = notice.clone();
        group
            .spawn(poll_fn(move |cx| {
                let poll = (thread::current().id(), cx.waker().clone());
                announce.send(poll).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
                if id == 0 {
                    Poll::Ready(token.take().unwrap())
                } else {
                    Poll::Pending
                }
            }))
            .unwrap();
        active.push(visits.recv_timeout(LIMIT).unwrap());
    }
    assert_ne!(active[0].0, active[1].0);
    let starts = Arc::new(AtomicUsize::new(0));
    for id in 2..4 {
        let token = Retire(id, send.clone());
        let polls = starts.clone();
        group
            .spawn(async move {
                polls.fetch_add(1, Ordering::SeqCst);
                token
            })
            .unwrap();
    }
    let listener = Arc::<Listener>::default();
    {
        let mut join = std::pin::pin!(group.join_next());
        let wake = Waker::from(listener.clone());
        let mut cx = Context::from_waker(&wake);
        assert!(join.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(Arc::strong_count(&listener), 1);
    assert_eq!(group.len(), 4);
    drop(group);
    drop((send, notice));
    for resume in release {
        resume.send(()).unwrap();
    }
    let mut seen = [false; 4];
    let mut queued = [0; 2];
    for _ in 0..4 {
        let (id, worker) = retired.recv_timeout(LIMIT).unwrap();
        assert!(!seen[id]);
        seen[id] = true;
        if id < 2 {
            assert!(!in_place || worker == active[id].0);
        } else {
            assert_ne!(worker, thread::current().id());
            if let Some(owner) = active.iter().position(|child| child.0 == worker) {
                queued[owner] += 1;
            }
        }
    }

    assert!(!in_place || queued == [1, 1], "{queued:?}");
    // Refill the admission lanes before replaying both stale signals.
    let spawner = rt.spawner();
    let replacement = [0, 1].map(|id| {
        if in_place {
            rt.block_on(spawner.spawn_on_wait(id, pending::<()>()))
                .unwrap()
        } else {
            rt.block_on(spawner.spawn_wait(pending::<()>())).unwrap()
        }
    });
    for (_, stale) in active {
        stale.wake();
    }
    for handle in replacement {
        handle.abort();
        assert!(rt.block_on(handle).unwrap_err().is_cancelled());
    }
    rt.shutdown();
    assert_eq!(starts.load(Ordering::SeqCst), 0);
    assert_eq!(listener.0.load(Ordering::SeqCst), 0);
    assert_eq!(retired.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    let status = visits.try_recv().err();
    assert_eq!(status, Some(mpsc::TryRecvError::Disconnected));
}

#[test]
fn each_cleanup_at_the_end_returns_its_place() {
    end_with_three_tasks(false);
}

#[cfg(any())] // Fixed-core witnesses; see the switch coverage ledger.
#[path = "fixed/worker_cleanup.rs"]
mod fixed;

fn end_with_three_tasks(in_order: bool) {
    use std::{future::poll_fn, task::Poll};

    struct Charge {
        spawner: ritsu::runtime::Spawner,
        send: mpsc::Sender<(bool, usize)>,
        started: bool,
    }
    impl Drop for Charge {
        fn drop(&mut self) {
            let remaining = self.spawner.outstanding_tasks();
            let _ = self.send.send((self.started, remaining));
        }
    }

    // This worker has three charges at close. One is asleep inside
    // the executor, one is polling, and one still sits in the inbox.
    let rt = runtimes::new(1, 3).unwrap();
    let spawner = rt.spawner();
    let (send, events) = mpsc::channel();
    let (signal, first) = mpsc::channel();
    let local = Charge {
        spawner: spawner.clone(),
        send: send.clone(),
        started: true,
    };
    let sleeper = spawner
        .spawn(async move {
            let _charge = local;
            poll_fn(move |cx| {
                signal.send(cx.waker().clone()).unwrap();
                Poll::<()>::Pending
            })
            .await
        })
        .unwrap();
    let stale = first.recv_timeout(LIMIT).unwrap();
    let abort = sleeper.abort_handle();
    let (resume, gate) = mpsc::channel();
    let (entered, wait) = mpsc::channel();
    let active = spawner
        .spawn(async move {
            entered.send(()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
        })
        .unwrap();
    wait.recv_timeout(LIMIT).unwrap();
    let queued = Charge {
        spawner: spawner.clone(),
        send,
        started: false,
    };
    let unstarted = spawner.spawn(async move { drop(queued) }).unwrap();
    assert_eq!(spawner.outstanding_tasks(), 3);
    thread::scope(|scope| {
        scope.spawn(|| {
            let request = spawner.spawn_wait(pending::<()>());
            let error = LocalExecutor::new().run_until(request).unwrap_err();
            assert!(error.is_closed());
            resume.send(()).unwrap();
        });
        rt.shutdown();
    });

    let ex = LocalExecutor::new();
    ex.run_until(active).unwrap();
    assert!(ex.run_until(sleeper).unwrap_err().is_cancelled());
    assert!(ex.run_until(unstarted).unwrap_err().is_cancelled());
    let (first, second) = (events.try_recv().unwrap(), events.try_recv().unwrap());
    assert_eq!((first.1, second.1), (2, 1));
    assert_ne!(first.0, second.0);
    assert!(!in_order || first.0, "the unstarted task ended first");
    stale.wake();
    abort.abort();
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert_eq!(spawner.outstanding_tasks(), 0);
}

#[test]
fn abandoning_join_all_releases_only_the_busy_and_unstarted_charges() {
    use std::{
        future::Future,
        task::{Context, Waker},
    };

    struct Probe {
        name: &'static str,
        pool: ritsu::runtime::Spawner,
        log: mpsc::Sender<(&'static str, ThreadId, usize)>,
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            let live = self.pool.outstanding_tasks();
            let snapshot = (self.name, thread::current().id(), live);
            let _ = self.log.send(snapshot);
            panic!("isolated group disposal");
        }
    }

    let rt = runtimes::new(1, 2).unwrap();
    let (log, disposed) = mpsc::channel();
    let probe = |name| Probe {
        name,
        pool: rt.spawner(),
        log: log.clone(),
    };
    let mut group = rt.group();
    let prefix = probe("prefix");
    group.spawn(async move { prefix }).unwrap();
    let (started, worker) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    let busy = probe("busy");
    group
        .spawn(async move {
            started.send(thread::current().id()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
            busy
        })
        .unwrap();
    let owner = worker.recv_timeout(LIMIT).unwrap();
    // The first result is still unobserved but no longer occupies a seat.
    assert_eq!(rt.outstanding_tasks(), 1);
    let queued = probe("queued");
    let (began, unexpected) = mpsc::channel();
    group
        .spawn(async move {
            began.send(()).unwrap();
            queued
        })
        .unwrap();
    {
        let mut wait = std::pin::pin!(group.join_all());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        assert!(disposed.try_recv().is_err());
    }
    let first = disposed.recv_timeout(LIMIT).unwrap();
    assert_eq!(first, ("prefix", thread::current().id(), 2));
    resume.send(()).unwrap();
    // Late output is discarded after returning the busy reservation.
    // The queued future is destroyed before returning its own reservation.
    assert_eq!(disposed.recv_timeout(LIMIT).unwrap(), ("busy", owner, 1));
    assert_eq!(disposed.recv_timeout(LIMIT).unwrap(), ("queued", owner, 1));
    let pool = rt.spawner();
    rt.shutdown();
    assert_eq!(pool.outstanding_tasks(), 0);
    assert_eq!(unexpected.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert!(disposed.try_recv().is_err());
}

#[test]
fn worker_finishes_during_borrowed_group_observer_drop() {
    use std::{
        future::Future,
        sync::{Arc, Mutex},
        task::{Context, Wake, Waker},
    };

    struct Release {
        resume: mpsc::Sender<()>,
        published: Mutex<mpsc::Receiver<()>>,
        report: mpsc::Sender<bool>,
    }
    impl Wake for Release {
        fn wake(self: Arc<Self>) {
            let _ = self.report.send(false);
        }
    }
    impl Drop for Release {
        fn drop(&mut self) {
            let released = self.resume.send(()).is_ok();
            let proof = self.published.get_mut().unwrap().recv_timeout(LIMIT);
            let _ = self.report.send(released && proof.is_ok());
        }
    }

    let rt = runtimes::new(1, 2).unwrap();
    let (resume, gate) = mpsc::channel();
    let (started, busy) = mpsc::channel();
    let (log, disposed) = mpsc::channel();
    let mut group = rt.group();
    group
        .spawn(async move {
            started.send(()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
            Output(log)
        })
        .unwrap();
    busy.recv_timeout(LIMIT).unwrap();
    let (signal, published) = mpsc::channel();
    let witness = rt.spawn(async move { signal.send(()).unwrap() }).unwrap();
    let (report, outcome) = mpsc::channel();
    {
        let mut wait = std::pin::pin!(group.join_all());
        let wake = Waker::from(Arc::new(Release {
            resume,
            published: Mutex::new(published),
            report,
        }));
        let mut cx = Context::from_waker(&wake);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        drop(wake);
        assert!(outcome.try_recv().is_err());
    }
    assert!(outcome.recv_timeout(LIMIT).unwrap());
    rt.block_on(witness).unwrap();
    assert_eq!(
        disposed.recv_timeout(LIMIT).unwrap(),
        thread::current().id()
    );
    assert_eq!(outcome.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert_eq!(disposed.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn repeated_group_abort_keeps_results_across_a_busy_owner() {
    use std::{future::poll_fn, task::Poll};

    let rt = runtimes::new(1, 4).unwrap();
    let mut group = rt.group::<usize>();
    group.spawn(async { panic!("prefix") }).unwrap();
    let (published, escaped) = mpsc::channel();
    group
        .spawn(poll_fn(move |cx| {
            published.send(cx.waker().clone()).unwrap();
            Poll::Pending
        }))
        .unwrap();
    let stale = escaped.recv_timeout(LIMIT).unwrap();
    let (started, active) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    group
        .spawn(async move {
            started.send(()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
            42
        })
        .unwrap();
    active.recv_timeout(LIMIT).unwrap();
    let (began, unexpected) = mpsc::channel();
    group
        .spawn(async move {
            began.send(()).unwrap();
            87
        })
        .unwrap();
    // The panic has been published, one child is suspended, one poll is
    // running and the last child is still waiting for its first poll.
    group.abort_all();
    stale.wake_by_ref();
    group.abort_all();
    assert_eq!(group.len(), 4);
    assert_eq!(rt.outstanding_tasks(), 3);
    resume.send(()).unwrap();
    let mut results = rt.block_on(group.join_all()).into_iter();
    let panic = results.next().unwrap().unwrap_err().into_panic();
    assert_eq!(panic.downcast_ref(), Some(&"prefix"));
    assert!(results.next().unwrap().unwrap_err().is_cancelled());
    assert_eq!(results.next().unwrap(), Ok(42));
    assert!(results.next().unwrap().unwrap_err().is_cancelled());
    assert!(results.next().is_none());
    stale.wake();
    rt.shutdown();
    assert_eq!(unexpected.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    let status = escaped.try_recv().err();
    assert_eq!(status, Some(mpsc::TryRecvError::Disconnected));
}

#[test]
fn closing_between_abort_and_pending_retires_the_armed_poll_once() {
    use std::{future::poll_fn, task::Poll};

    for withdraw in [false, true] {
        let rt = runtimes::new(2, 1).unwrap();
        let pool = rt.spawner();
        let (started, seen) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let (log, disposed) = mpsc::channel();
        let token = Output(log);
        let body = poll_fn(move |cx| {
            let _retain = &token;
            let signal = (thread::current().id(), cx.waker().clone());
            started.send(signal).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
            Poll::<()>::Pending
        });
        let task = pool.spawn(body).unwrap();
        let (_, stale) = seen.recv_timeout(LIMIT).unwrap();
        let abort = task.abort_handle();
        for value in 0..4 {
            stale.wake_by_ref();
            abort.abort();
            let other = pool.spawn(async move { value }).unwrap();
            assert_eq!(rt.block_on(other), Ok(value));
            assert_eq!(pool.outstanding_tasks(), 1);
        }
        let kept = if withdraw {
            drop(task);
            None
        } else {
            Some(task)
        };
        let _filler = pool.spawn(pending::<()>()).unwrap();
        let stopping = thread::spawn(move || rt.shutdown());
        // The runtime is full, and the blocked owner cannot return a slot. A closed refusal is
        // therefore a deterministic barrier before the poll returns.
        let local = LocalExecutor::new();
        let denied = local.run_until(pool.spawn_wait(async {}));
        let Err(error) = denied else {
            panic!("closed worker accepted a submission");
        };
        assert_eq!(error.kind(), SpawnErrorKind::Closed);
        stale.wake_by_ref();
        resume.send(()).unwrap();
        stopping.join().unwrap();
        if let Some(kept) = kept {
            assert!(local.run_until(kept).unwrap_err().is_cancelled());
        }
        assert_ne!(
            disposed.recv_timeout(LIMIT).unwrap(),
            thread::current().id()
        );
        abort.abort();
        stale.wake();
        assert_eq!(pool.outstanding_tasks(), 0);
        assert_eq!(disposed.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        let status = seen.try_recv().err();
        assert_eq!(status, Some(mpsc::TryRecvError::Disconnected));
    }
}
