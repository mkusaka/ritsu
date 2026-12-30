// Compiled by tests/signal.rs here and in ritsu-core-proto, with `ritsu` as a name for each.
use ritsu::{
    signal::{ctrl_c, shutdown, Signal, SignalKind, Termination},
    time::timeout,
    LocalExecutor, Runtime,
};
use std::{
    future::{poll_fn, Future},
    io,
    pin::pin,
    sync::{Mutex, MutexGuard},
    task::Poll,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);

// Signals and the readiness driver are shared by the whole test process.
fn exclusive() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("the signal was lost")
}
fn raise(kind: SignalKind) {
    signal_hook::low_level::raise(kind.as_raw()).unwrap();
}
/// Inside of an executor, because the new core has nothing to wait with outside of one.
fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
    let mut future = pin!(future);
    LocalExecutor::new().run_until(poll_fn(|context| Poll::Ready(future.as_mut().poll(context))))
}

#[test]
fn deliveries_coalesce_and_are_consumed() {
    let _guard = exclusive();
    let mut signal = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    assert!(poll_once(signal.recv()).is_pending());
    // More deliveries than one drain buffer or even a full socket holds.
    for _ in 0..20_000 {
        raise(SignalKind::USER_DEFINED1);
    }
    within(signal.recv()).unwrap();
    assert!(poll_once(signal.recv()).is_pending());
    raise(SignalKind::USER_DEFINED1);
    within(signal.recv()).unwrap();
}

#[test]
fn every_listener_observes_a_delivery_and_only_its_kind() {
    let _guard = exclusive();
    let mut first = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    let mut second = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    let mut other = Signal::new(SignalKind::USER_DEFINED2).unwrap();
    raise(SignalKind::USER_DEFINED1);
    within(first.recv()).unwrap();
    within(second.recv()).unwrap();
    assert!(poll_once(other.recv()).is_pending());
    // Dropping one listener leaves the others registered.
    drop(first);
    raise(SignalKind::USER_DEFINED1);
    within(second.recv()).unwrap();
}

#[test]
fn a_cancelled_wait_keeps_the_delivery() {
    let _guard = exclusive();
    let mut signal = Signal::new(SignalKind::USER_DEFINED2).unwrap();
    {
        let mut wait = pin!(signal.recv());
        assert!(poll_once(wait.as_mut()).is_pending());
        raise(SignalKind::USER_DEFINED2);
    }
    within(signal.recv()).unwrap();
}

#[test]
fn a_worker_task_is_woken_by_a_later_delivery() {
    let _guard = exclusive();
    let runtime = Runtime::new(1, 4).unwrap();
    let mut signal = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    let (ready, waiting) = std::sync::mpsc::channel();
    let task = runtime
        .spawn(async move {
            ready.send(()).unwrap();
            signal.recv().await
        })
        .unwrap();
    waiting.recv_timeout(LIMIT).unwrap();
    raise(SignalKind::USER_DEFINED1);
    assert!(matches!(within(task), Ok(Ok(()))));
    runtime.shutdown();
}

#[test]
fn termination_futures_listen_before_their_first_poll() {
    let _guard = exclusive();
    let interrupted = ctrl_c();
    let stopped = shutdown();
    raise(SignalKind::INTERRUPT);
    within(interrupted).unwrap();
    assert_eq!(within(stopped).unwrap(), SignalKind::INTERRUPT);
    let stopped = shutdown();
    raise(SignalKind::TERMINATE);
    assert_eq!(within(stopped).unwrap(), SignalKind::TERMINATE);
    // Without a listener the signal is ignored. The default would kill us.
    raise(SignalKind::TERMINATE);
}

#[test]
fn termination_requests_can_repeat_during_a_drain() {
    let _guard = exclusive();
    let mut requests = Termination::new().unwrap();
    // The driver can report SIGTERM first, but that depends on the time.
    for _ in 0..50 {
        assert!(poll_once(requests.recv()).is_pending());
        raise(SignalKind::TERMINATE);
        raise(SignalKind::INTERRUPT);
        // Neither kind hides the other.
        assert_eq!(within(requests.recv()).unwrap(), SignalKind::INTERRUPT);
        assert_eq!(within(requests.recv()).unwrap(), SignalKind::TERMINATE);
    }
    assert!(poll_once(requests.recv()).is_pending());
    raise(SignalKind::INTERRUPT);
    assert_eq!(within(requests.recv()).unwrap(), SignalKind::INTERRUPT);
}

#[test]
fn a_later_interrupt_does_not_overtake_a_pending_termination() {
    let _guard = exclusive();
    let mut requests = Termination::new().unwrap();
    raise(SignalKind::TERMINATE);
    raise(SignalKind::INTERRUPT);
    assert_eq!(within(requests.recv()).unwrap(), SignalKind::INTERRUPT);
    raise(SignalKind::INTERRUPT);
    assert_eq!(within(requests.recv()).unwrap(), SignalKind::TERMINATE);
    assert_eq!(within(requests.recv()).unwrap(), SignalKind::INTERRUPT);
}

#[test]
fn unusable_signals_are_errors() {
    let _guard = exclusive();
    for number in signal_hook::consts::FORBIDDEN {
        let error = Signal::new(SignalKind::from_raw(*number)).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
    assert!(Signal::new(SignalKind::from_raw(100_000)).is_err());
    assert!(Signal::new(SignalKind::from_raw(-1)).is_err());
}
