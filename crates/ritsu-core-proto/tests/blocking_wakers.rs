//! Wakers are code of a user and can block. Then nothing else may wait for them: not the result of a
//! task, not a shutdown with a limit, and nobody who waits for something else.
use ritsu_core_proto::{
    runtime::{block_on, Builder, Runtime},
    scope::{Limits, Scope},
    source::sleep,
    task::JoinError,
};
use std::{
    future::{pending, Future},
    pin::Pin,
    sync::{mpsc, Arc, Mutex},
    task::{Context, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

/// Enough for a few workers to end, also on a busy machine and in Miri.
const SHORT: Duration = Duration::from_millis(if cfg!(miri) { 10_000 } else { 500 });
/// A waker gives up after this time. What waited for one is far too late.
const LONG: Duration = SHORT.saturating_mul(40);

/// A waker that says when it is called, and blocks until the [`Gate`] is dropped.
struct Blocks {
    called: mpsc::Sender<()>,
    gate: Mutex<mpsc::Receiver<()>>,
}
impl Wake for Blocks {
    fn wake(self: Arc<Self>) {
        let _ = self.called.send(());
        let _ = self.gate.lock().unwrap().recv_timeout(LONG);
    }
}
struct Gate {
    called: mpsc::Receiver<()>,
    _open: mpsc::Sender<()>,
}
impl Gate {
    fn is_blocked(&self) {
        self.called.recv_timeout(LONG).expect("nobody called it");
    }
}
fn blocks() -> (Waker, Gate) {
    let (called, wait) = mpsc::channel();
    let (open, gate) = mpsc::channel();
    let waker = Waker::from(Arc::new(Blocks {
        called,
        gate: Mutex::new(gate),
    }));
    let gate = Gate {
        called: wait,
        _open: open,
    };
    (waker, gate)
}

fn poll<F: Future>(future: &mut Pin<Box<F>>, waker: &Waker) -> std::task::Poll<F::Output> {
    future.as_mut().poll(&mut Context::from_waker(waker))
}

/// The result of a call that must not wait for a waker. Those give up only after [`LONG`].
fn soon<T: Send + 'static>(call: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, wait) = mpsc::channel();
    thread::spawn(move || done.send(call()));
    wait.recv_timeout(LONG / 4)
        .expect("it waited for the waker")
}

fn full(workers: usize, tasks: usize) -> (Runtime, Vec<ritsu_core_proto::task::Handle<()>>) {
    let runtime = Builder::new(workers).limit(tasks).build().unwrap();
    let held = (0..tasks).map(|_| runtime.spawn(pending())).collect();
    (runtime, held)
}

#[test]
fn a_result_does_not_wait_for_whoever_gets_the_place() {
    // Once for the places of the runtime, once for those of a scope.
    for scoped in [false, true] {
        let runtime = Builder::new(3).limit(2).build().unwrap();
        let limits = Limits {
            tasks: Some(1),
            ..Limits::default()
        };
        let scope = Scope::new(runtime.spawner(), limits);
        let (go, gone) = ritsu::channel::bounded::<()>(1);
        let work = async move { gone.recv().await.unwrap() };
        let child = if scoped {
            scope.try_spawn(work).unwrap()
        } else {
            runtime.spawn(work)
        };
        let parent = runtime.spawn(child);
        let (waker, gate) = blocks();
        let spawner = runtime.spawner();
        let mut in_scope = Box::pin(scope.reserve());
        let mut in_runtime = Box::pin(spawner.spawn_wait(async {}));
        if scoped {
            assert!(poll(&mut in_scope, &waker).is_pending());
        } else {
            assert!(poll(&mut in_runtime, &waker).is_pending());
        }
        // By now the parent waits, so it depends on being called.
        thread::sleep(SHORT);
        go.try_send(()).unwrap();
        assert_eq!(soon(move || block_on(parent)), Ok(Ok(())));
        gate.is_blocked();
    }
}

/// Two tasks are spare, and one call for them comes only after the delivery. A waker that blocks in
/// it must not hold them: another worker is called by the look at the others, or without one at once.
#[test]
fn a_waker_that_blocks_holds_no_task_that_it_has_woken() {
    struct WakesAndBlocks {
        tasks: Mutex<Vec<Waker>>,
        ran: Mutex<mpsc::Receiver<()>>,
        result: mpsc::Sender<(Option<String>, Option<Duration>)>,
    }
    impl Wake for WakesAndBlocks {
        fn wake(self: Arc<Self>) {
            self.tasks.lock().unwrap().drain(..).for_each(Waker::wake);
            let begin = Instant::now();
            let ran = self.ran.lock().unwrap();
            let both = (0..2).all(|_| ran.recv_timeout(LONG / 4).is_ok());
            let name = thread::current().name().map(str::to_owned);
            let _ = self.result.send((name, both.then(|| begin.elapsed())));
        }
    }
    for watched in [true, false] {
        let builder = Builder::new(2).thread_name("two");
        let runtime = if watched {
            builder.build()
        } else {
            builder.watch(None).build()
        };
        let runtime = runtime.unwrap();
        let (register, registered) = mpsc::channel();
        let (run, ran) = mpsc::channel();
        let tasks: Vec<_> = (0..2)
            .map(|_| {
                let (register, run) = (register.clone(), run.clone());
                let mut is_first = true;
                runtime.spawn(std::future::poll_fn(move |cx| {
                    if std::mem::take(&mut is_first) {
                        register.send(cx.waker().clone()).unwrap();
                        return std::task::Poll::Pending;
                    }
                    run.send(()).unwrap();
                    std::task::Poll::Ready(())
                }))
            })
            .collect();
        let wakers = (0..2).map(|_| registered.recv().unwrap()).collect();
        let (result, wait) = mpsc::channel();
        let waker = Waker::from(Arc::new(WakesAndBlocks {
            tasks: Mutex::new(wakers),
            ran: Mutex::new(ran),
            result,
        }));
        // Both workers sleep by then, and one of them delivers the timer.
        let mut timer = Box::pin(sleep(SHORT));
        runtime.block_on(async { assert!(poll(&mut timer, &waker).is_pending()) });
        let (name, waited) = wait.recv_timeout(LONG).unwrap();
        assert!(name.is_some_and(|name| name != "two-lookout"));
        let waited = waited.expect("the tasks waited for the waker");
        println!("watched {watched}: both ran after {waited:?}");
        for task in tasks {
            assert_eq!(block_on(task), Ok(()));
        }
    }
}

#[test]
#[cfg(not(miri))]
fn a_blocked_lookout_keeps_neither_earlier_tasks_nor_shutdown() {
    let runtime = Builder::new(1).build().unwrap();
    let (waker, gate) = blocks();
    let (release, wait) = mpsc::channel::<()>();
    let (registered, ready) = mpsc::channel();
    let first = runtime.spawn(async move {
        let mut timer = Box::pin(sleep(Duration::from_millis(2)));
        std::future::poll_fn(|cx| {
            assert!(timer.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        registered.send(()).unwrap();
        timer.await;
    });
    ready.recv_timeout(SHORT).unwrap();
    let worker = runtime.spawn(async move {
        let mut later = Box::pin(sleep(Duration::from_millis(3)));
        assert!(poll(&mut later, &waker).is_pending());
        wait.recv_timeout(LONG).unwrap();
    });
    gate.is_blocked();
    release.send(()).unwrap();
    soon(move || block_on(worker)).unwrap();
    soon(move || block_on(first)).unwrap();
    soon(move || runtime.shutdown(SHORT)).unwrap();
    drop(gate);
}

#[test]
fn a_shutdown_keeps_its_limit_whatever_a_waker_does() {
    for background in [false, true] {
        let (runtime, held) = full(2, 2);
        let (place, first) = blocks();
        let (timer, second) = blocks();
        let spawner = runtime.spawner();
        let mut wait = Box::pin(spawner.spawn_wait(async {}));
        assert!(poll(&mut wait, &place).is_pending());
        let mut later = Box::pin(sleep(LONG * 100));
        runtime.block_on(async { assert!(poll(&mut later, &timer).is_pending()) });
        // Every task and every worker is gone, so this is no error.
        soon(move || {
            if background {
                runtime.shutdown_background();
                return Ok(());
            }
            let begin = Instant::now();
            let result = runtime.shutdown(SHORT);
            assert!(begin.elapsed() < LONG / 4);
            result
        })
        .unwrap();
        first.is_blocked();
        second.is_blocked();
        for task in held {
            assert_eq!(soon(move || block_on(task)), Err(JoinError::Cancelled));
        }
    }
}

#[test]
fn whoever_waits_is_told_although_all_workers_are_stuck() {
    let runtime = Builder::new(1).limit(1).build().unwrap();
    let (started, wait) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let stuck = runtime.spawn(async move {
        started.send(()).unwrap();
        let _ = gate.recv_timeout(LONG);
    });
    wait.recv().unwrap();
    let spawner = runtime.spawner();
    let waiting =
        thread::spawn(move || block_on(async { spawner.spawn_wait(async {}).await.await }));
    thread::sleep(SHORT);
    let error = runtime
        .shutdown_graceful(Duration::ZERO, SHORT)
        .unwrap_err();
    assert_eq!(error.workers, [0]);
    let result = soon(move || waiting.join().unwrap());
    assert_eq!(result, Err(JoinError::Closed));
    assert!(!stuck.is_finished());
    drop(release);
    assert_eq!(block_on(stuck), Ok(()));
}

#[test]
fn a_permit_gives_both_places_back_before_it_tells_anybody() {
    let runtime = Builder::new(2).limit(1).build().unwrap();
    let limits = Limits {
        tasks: Some(1),
        ..Limits::default()
    };
    let scope = Scope::new(runtime.spawner(), limits);
    let permit = block_on(scope.reserve()).unwrap();
    let (waker, gate) = blocks();
    let mut next = Box::pin(scope.reserve());
    assert!(poll(&mut next, &waker).is_pending());
    let dropped = thread::spawn(move || drop(permit));
    gate.is_blocked();
    // The place in the runtime is free as well.
    let task = runtime.spawn(async { 7 });
    assert_eq!(soon(move || block_on(task)), Ok(7));
    drop(gate);
    dropped.join().unwrap();
}

#[test]
fn a_join_with_time_does_not_signal_before_the_worker_exits() {
    let (waker, gate) = blocks();
    let worker = thread::spawn(move || waker.wake());
    gate.is_blocked();
    let (done, result) = mpsc::channel();
    let joiner = thread::spawn(move || {
        ritsu_core_proto::closing::join(vec![worker], Some(Instant::now() + LONG));
        done.send(()).unwrap();
    });
    let early = result.recv_timeout(SHORT);
    drop(gate);
    joiner.join().unwrap();
    assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
    result.try_recv().unwrap();
}

#[test]
fn a_value_of_the_thread_that_blocks_does_not_hold_a_shutdown() {
    struct Slow(mpsc::Receiver<()>);
    impl Drop for Slow {
        fn drop(&mut self) {
            let _ = self.0.recv_timeout(LONG);
        }
    }
    thread_local!(static VALUE: std::cell::RefCell<Option<Slow>> = const { std::cell::RefCell::new(None) });
    let runtime = Builder::new(1).build().unwrap();
    let (open, gate) = mpsc::channel();
    block_on(runtime.spawn(async move { VALUE.set(Some(Slow(gate))) })).unwrap();
    // The worker has left the runtime, so nothing is reported.
    assert_eq!(soon(move || runtime.shutdown(SHORT)), Ok(()));
    drop(open);
}

#[test]
fn whoever_has_a_result_finds_the_place_of_that_task() {
    let runtime = Builder::new(2).limit(1).build().unwrap();
    for round in 0..if cfg!(miri) { 20 } else { 2_000 } {
        assert_eq!(block_on(runtime.spawn(async move { round })), Ok(round));
    }
}

#[test]
fn a_shutdown_with_time_waits_until_everybody_was_told() {
    struct Slow(mpsc::Sender<()>);
    impl Wake for Slow {
        fn wake(self: Arc<Self>) {
            thread::sleep(SHORT);
            self.0.send(()).unwrap();
        }
    }
    let (runtime, _held) = full(2, 1);
    let (told, wait) = mpsc::channel();
    let waker = Waker::from(Arc::new(Slow(told)));
    let spawner = runtime.spawner();
    let mut place = Box::pin(spawner.spawn_wait(async {}));
    assert!(poll(&mut place, &waker).is_pending());
    runtime.shutdown(LONG).unwrap();
    wait.try_recv().expect("it is not told yet");
}

#[test]
fn a_cancelled_wait_tells_the_next_one_before_it_drops_its_waker() {
    struct Slow(Mutex<mpsc::Receiver<()>>);
    impl Wake for Slow {
        fn wake(self: Arc<Self>) {
            unreachable!("it is cancelled before");
        }
    }
    impl Drop for Slow {
        fn drop(&mut self) {
            let _ = self.0.lock().unwrap().recv_timeout(LONG);
        }
    }
    let runtime = Builder::new(1).build().unwrap();
    let limits = Limits {
        bytes: Some(2),
        ..Limits::default()
    };
    let scope = Scope::new(runtime.spawner(), limits);
    let held = scope.try_charge(1).unwrap();
    // The first one needs more than there is. The second one is smaller and waits behind it.
    let (open, gate) = mpsc::channel();
    let own = scope.clone();
    let mut first = Box::pin(async move { own.charge(2).await.map(drop) });
    assert!(poll(&mut first, &Waker::from(Arc::new(Slow(Mutex::new(gate))))).is_pending());
    let (told, wait) = mpsc::channel();
    let second = thread::spawn(move || {
        let mut charge = Box::pin(scope.charge(1));
        assert!(poll(&mut charge, Waker::noop()).is_pending());
        told.send(()).unwrap();
        block_on(charge).map(drop)
    });
    wait.recv().unwrap();
    thread::sleep(SHORT);
    let cancelled = thread::spawn(move || drop(first));
    assert_eq!(soon(move || second.join().unwrap()), Ok(()));
    drop(open);
    cancelled.join().unwrap();
    drop(held);
}
