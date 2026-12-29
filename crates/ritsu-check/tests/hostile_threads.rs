//! Wakers that block, in the present core. Its workers and its driver have no simulated world, so
//! these are threads of the system. A call that must return has far more time than it needs.
//! What stands still by design is in docs/runtime.md, "A waker must not block".
#![cfg(not(miri))]
use ritsu::{io::Async, time::sleep, LocalExecutor, Runtime};
use ritsu_check::hostile::{
    Gate,
    Pace::Stops,
    When::{Called, Dropped},
};
use std::{
    future::Future,
    io::Write,
    os::unix::net::UnixStream,
    pin::Pin,
    sync::mpsc,
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};

const SHORT: Duration = Duration::from_millis(10);
const LONG: Duration = Duration::from_secs(3600);

type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Fails if this does not return although nothing that it needs is stopped.
fn returns<T: Send + 'static>(
    gate: &Gate,
    what: &str,
    call: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (done, result) = mpsc::channel();
    thread::spawn(move || done.send(call()));
    let result = result.recv_timeout(Duration::from_secs(20));
    result.unwrap_or_else(|_| {
        // Or the end of a runtime would hang.
        gate.open();
        panic!("beside a waker that blocks, this does not return: {what}")
    })
}

fn poll_with(future: &mut Work, waker: &Waker) -> Poll<()> {
    future.as_mut().poll(&mut Context::from_waker(waker))
}

fn until_stopped(gate: &Gate) {
    returns(gate, "the waker is called", {
        let gate = gate.clone();
        move || {
            while gate.inside().is_empty() {
                thread::yield_now();
            }
        }
    });
}

/// A socket with something to read soon, and the end that keeps it open.
fn socket() -> (Work, UnixStream) {
    let (one, two) = UnixStream::pair().unwrap();
    let one = Async::new(one).unwrap();
    let work = async move { one.readable().await.unwrap() };
    (Box::pin(work), two)
}

#[test]
fn a_timer_can_start_and_end_while_the_timer_thread_is_stopped() {
    let gate = Gate::threads();
    let mut first: Work = Box::pin(sleep(SHORT));
    assert!(poll_with(&mut first, &gate.waker(Called, Stops)).is_pending());
    until_stopped(&gate);
    returns(&gate, "start and drop another timer", || {
        let mut other: Work = Box::pin(sleep(LONG));
        assert!(poll_with(&mut other, Waker::noop()).is_pending());
    });
    returns(&gate, "a timer in a runtime", || {
        let runtime = Runtime::new(1, 4).unwrap();
        runtime
            .block_on(runtime.spawn(sleep(SHORT)).unwrap())
            .unwrap();
    });
    gate.open();
    // Both threads serve the whole process, so the next test needs them.
    returns(&gate, "a timer after the end", || {
        LocalExecutor::new().run_until(sleep(SHORT))
    });
}

#[test]
fn a_socket_in_a_runtime_is_served_while_the_reactor_thread_is_stopped() {
    let gate = Gate::threads();
    let (mut first, mut peer) = socket();
    assert!(poll_with(&mut first, &gate.waker(Called, Stops)).is_pending());
    peer.write_all(b"x").unwrap();
    until_stopped(&gate);
    returns(&gate, "read in a runtime", || {
        let runtime = Runtime::new(1, 4).unwrap();
        let (read, mut peer) = socket();
        let read = runtime.spawn(read).unwrap();
        thread::sleep(SHORT);
        peer.write_all(b"x").unwrap();
        runtime.block_on(read).unwrap();
    });
    gate.open();
}

// The worker drops an old waker when a timer gets a new one. That must not be under the lock of its
// timers, because others can drop timers that wait there.
#[test]
fn a_timer_of_a_worker_can_end_while_the_worker_drops_a_waker() {
    let gate = Gate::threads();
    let runtime = Runtime::new(1, 4).unwrap();
    let (send, there) = mpsc::channel();
    let stops = gate.waker(Dropped, Stops);
    let task = runtime
        .spawn(async move {
            let mut lent: Work = Box::pin(sleep(LONG));
            assert!(poll_with(&mut lent, Waker::noop()).is_pending());
            send.send(lent).unwrap();
            let mut own: Work = Box::pin(sleep(LONG));
            assert!(poll_with(&mut own, &stops).is_pending());
            drop(stops);
            // The clone in the timer is the last one.
            assert!(poll_with(&mut own, Waker::noop()).is_pending());
        })
        .unwrap();
    let lent = there.recv().unwrap();
    until_stopped(&gate);
    returns(&gate, "drop a timer that waits at the worker", move || {
        drop(lent)
    });
    gate.open();
    runtime.block_on(task).unwrap();
}

#[test]
fn others_go_on_while_a_join_waker_blocks_its_worker() {
    let gate = Gate::threads();
    let runtime = Runtime::new(2, 8).unwrap();
    let spawner = runtime.spawner();
    let (send, finished) = mpsc::channel();
    let ends = spawner
        .spawn(async move {
            sleep(SHORT).await;
            let thread = thread::current();
            let index = thread.name().unwrap().rsplit('-').next().unwrap();
            send.send(index.parse::<usize>().unwrap()).unwrap();
        })
        .unwrap();
    let mut join: Work = Box::pin(async move { ends.await.unwrap() });
    assert!(poll_with(&mut join, &gate.waker(Called, Stops)).is_pending());
    until_stopped(&gate);
    returns(&gate, "a task of the other worker", {
        let task = spawner.spawn(sleep(SHORT)).unwrap();
        move || LocalExecutor::new().run_until(task).unwrap()
    });
    // The result is there although the waker has not returned.
    returns(&gate, "take the result", move || {
        assert!(poll_with(&mut join, Waker::noop()).is_ready());
    });
    returns(&gate, "a shutdown with a limit", move || {
        let error = runtime.shutdown_timeout(SHORT).unwrap_err();
        let blocked = finished.try_recv().unwrap();
        assert!(error
            .workers()
            .iter()
            .any(|worker| worker.index() == blocked));
    });
    gate.open();
}
