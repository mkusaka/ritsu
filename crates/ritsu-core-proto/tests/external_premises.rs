#![cfg(not(miri))]

use ritsu_core_proto::{
    runtime::{block_on, Builder, Runtime},
    scope::{Limits, Scope},
    task::JoinError,
    LocalExecutor,
};
use std::{
    future::{pending, poll_fn, Future},
    pin::pin,
    sync::mpsc,
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

fn runtime(builder: Builder) -> Runtime {
    #[cfg(feature = "replacement-candidate")]
    let builder = builder.replacement_candidate(
        std::env::var("RITSU_TEST_CANDIDATE_LAYOUT").as_deref() == Ok("owned"),
    );
    builder.build().unwrap()
}

fn bounded(test: impl FnOnce() + Send + 'static) {
    let (done, result) = mpsc::channel();
    let test = thread::spawn(move || {
        test();
        done.send(()).unwrap();
    });
    assert_ne!(
        result.recv_timeout(LIMIT * 2),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    test.join().unwrap();
}

struct OnDrop<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        self.0.take().unwrap()();
    }
}

fn single_place(runtime: &Runtime) -> Scope {
    Scope::new(
        runtime.spawner(),
        Limits {
            tasks: Some(1),
            ..Limits::default()
        },
    )
}

#[cfg(unix)]
#[test]
fn interrupted_first_read_retries_before_watch_installation() {
    use ritsu_core_proto::source::Io;
    use std::{
        io::{self, Read, Write},
        os::unix::net::UnixStream,
    };

    bounded(|| {
        let (socket, mut writer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        writer.write_all(b"x").unwrap();
        let socket = Io::new(socket);
        let mut calls = 0;
        let mut byte = [0];
        {
            let read = pin!(socket.read_with(|mut socket| {
                calls += 1;
                if calls == 1 {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                socket.read(&mut byte)
            }));
            assert!(matches!(
                read.poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(Ok(1))
            ));
        }
        assert_eq!(byte, *b"x");
    });
}

#[test]
fn local_root_accepts_a_remote_wake_with_no_result() {
    bounded(|| {
        let owner = LocalExecutor::new();
        let (registered, observe) = mpsc::channel::<Waker>();
        let (send, receive) = mpsc::channel();
        let producer = thread::spawn(move || {
            observe.recv_timeout(LIMIT).unwrap().wake();
            let last = observe.recv_timeout(LIMIT).unwrap();
            send.send(42).unwrap();
            last.wake();
        });
        let mut polls = 0;
        let value = owner.run_until(poll_fn(|cx| {
            if let Ok(value) = receive.try_recv() {
                return Poll::Ready(value);
            }
            if polls < 2 {
                registered.send(cx.waker().clone()).unwrap();
            }
            polls += 1;
            Poll::Pending
        }));
        producer.join().unwrap();
        assert_eq!(value, 42);
        assert!(polls >= 2);
    });
}

#[test]
fn local_cancellation_destructor_drives_another_executor() {
    bounded(|| {
        use std::{cell::Cell, rc::Rc};
        let owner = LocalExecutor::new();
        let nested = LocalExecutor::new();
        let observed = Rc::new(Cell::new(false));
        let peer = observed.clone();
        let guard = OnDrop(Some(move || nested.run_until(async { peer.set(true) })));
        let task = owner.spawn_local(async move {
            let _guard = guard;
            pending::<()>().await;
        });
        assert!(owner.tick());
        task.abort();
        assert!(owner.run_until(task).is_err());
        assert_eq!(owner.run_until(owner.spawn_local(async { 17 })), Ok(17));
        assert!(observed.get());
    });
}

#[test]
fn blocked_scoped_destructor_does_not_release_its_place_early() {
    bounded(|| {
        let runtime = runtime(Builder::new(2));
        let scope = single_place(&runtime);
        let (enter, entered) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        let (started, start) = mpsc::channel();
        let guard = OnDrop(Some(move || {
            enter.send(()).unwrap();
            let _ = gate.recv_timeout(2 * LIMIT);
        }));
        let task = scope
            .try_spawn(async move {
                let _guard = guard;
                started.send(()).unwrap();
                pending::<()>().await;
            })
            .unwrap();
        start.recv_timeout(LIMIT).unwrap();
        task.abort();
        entered.recv_timeout(LIMIT).unwrap();
        assert_eq!(scope.used().tasks, Some(1));
        assert_eq!(block_on(runtime.spawn(async { 23 })), Ok(23));
        release.send(()).unwrap();
        assert_eq!(block_on(task), Err(JoinError::Cancelled));
        assert!(block_on(scope.reserve()).is_ok());
        runtime.shutdown(LIMIT).unwrap();
    });
}

#[test]
fn panicking_scoped_destructor_returns_both_places() {
    bounded(|| {
        let runtime = runtime(Builder::new(1).limit(1));
        let scope = single_place(&runtime);
        let (enter, entered) = mpsc::channel();
        let guard = OnDrop(Some(move || {
            enter.send(()).unwrap();
            std::panic::resume_unwind(Box::new(()));
        }));
        let task = scope
            .try_spawn(async move {
                let _guard = guard;
                pending::<()>().await;
            })
            .unwrap();
        task.abort();
        assert!(block_on(task).is_err());
        entered.try_recv().unwrap();
        let next = block_on(scope.spawn_wait(async { 31 })).unwrap();
        assert_eq!(block_on(next), Ok(31));
        runtime.shutdown(LIMIT).unwrap();
    });
}

#[cfg(feature = "test-clock")]
mod clock {
    use super::*;
    use ritsu_core_proto::{
        room::NoRoom,
        time::{sleep, TestClock},
    };

    #[test]
    fn a_jump_retires_crossed_timers_but_not_a_later_one() {
        let clock = TestClock::new();
        let tick = Duration::from_secs(3600);
        use std::{sync::Arc, task::Wake};
        struct Report(mpsc::Sender<usize>, usize);
        impl Wake for Report {
            fn wake(self: Arc<Self>) {
                self.0.send(self.1).unwrap();
            }
        }
        let (send, events) = mpsc::channel();
        let mut timers = [tick, 2 * tick, 2 * tick, 3 * tick]
            .map(|delay| Box::pin(clock.enter(|| sleep(delay))));
        for (id, timer) in timers.iter_mut().enumerate() {
            let wake = Waker::from(Arc::new(Report(send.clone(), id)));
            assert!(timer
                .as_mut()
                .poll(&mut Context::from_waker(&wake))
                .is_pending());
        }
        let [mut first, mut second, cancelled, mut later] = timers;
        drop(cancelled);
        clock.advance(2 * tick);
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [0, 1]);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(first.as_mut().poll(&mut cx).is_ready());
        assert!(second.as_mut().poll(&mut cx).is_ready());
        clock.advance(tick);
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [3]);
        assert!(later.as_mut().poll(&mut cx).is_ready());
        assert!(!clock.advance_to_next());
    }

    #[test]
    fn closing_a_scope_notifies_waiters_without_advancing_its_clock() {
        bounded(|| {
            let clock = TestClock::new();
            let start = clock.now();
            let runtime = runtime(Builder::new(2));
            let scope = clock.enter(|| {
                Scope::new(
                    runtime.spawner(),
                    Limits {
                        tasks: Some(1),
                        time: Some(Duration::from_secs(3600)),
                        ..Limits::default()
                    },
                )
            });
            let held = block_on(scope.reserve()).unwrap();
            let mut reserve = pin!(scope.reserve());
            let (queued, seen) = mpsc::channel();
            let closer = thread::spawn({
                let scope = scope.clone();
                move || {
                    seen.recv_timeout(LIMIT).unwrap();
                    scope.close();
                }
            });
            let mut queued = Some(queued);
            let result = block_on(poll_fn(|cx| {
                let result = reserve.as_mut().poll(cx);
                if let Some(queued) = queued.take() {
                    assert!(result.is_pending());
                    queued.send(()).unwrap();
                }
                result
            }));
            closer.join().unwrap();
            assert!(matches!(result, Err(NoRoom::Closed)));
            assert_eq!(clock.now(), start);
            drop(held);
            runtime.shutdown(LIMIT).unwrap();
        });
    }
}
