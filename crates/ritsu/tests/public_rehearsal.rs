//! Run unchanged against the fixed predecessor and the public shared core.
use ritsu::{runtime::SpawnErrorKind, Runtime};
use std::{
    future::{pending, Future},
    sync::{mpsc, Arc},
    task::{Context, Wake, Waker},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(10);
struct Signal(mpsc::Sender<&'static str>, &'static str);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(self.1);
    }
}
struct DropNote(mpsc::Sender<()>);
impl Drop for DropNote {
    fn drop(&mut self) {
        self.0.send(()).unwrap();
    }
}

#[test]
fn public_lifecycle() {
    let runtime = Runtime::new(1, 1).unwrap();
    let (drop_note, dropped) = mpsc::channel();
    let guard = DropNote(drop_note);
    let mut held = runtime
        .spawn(async move {
            let _guard = guard;
            pending::<()>().await;
        })
        .unwrap();
    let rejected = runtime.spawn(async { 17 }).unwrap_err();
    assert_eq!(rejected.kind(), SpawnErrorKind::Full);
    println!("REHEARSAL full: {rejected}");
    assert_eq!(runtime.block_on(rejected.into_inner()), 17);

    let (signal, notified) = mpsc::channel();
    let waker = Waker::from(Arc::new(Signal(signal.clone(), "seat")));
    let join = Waker::from(Arc::new(Signal(signal, "join")));
    assert!(std::pin::Pin::new(&mut held)
        .poll(&mut Context::from_waker(&join))
        .is_pending());
    {
        let mut retry = std::pin::pin!(runtime.spawn_wait(async { 21 }));
        assert!(retry
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        held.abort();
        let first = notified.recv_timeout(LIMIT).unwrap();
        let second = notified.recv_timeout(LIMIT).unwrap();
        assert_ne!(first, second);
        println!("REHEARSAL wake order: {first}, {second}");
        dropped.try_recv().unwrap();
        assert!(runtime.block_on(held).unwrap_err().is_cancelled());
        let barger = match runtime.spawn(async { 13 }) {
            Ok(task) => {
                assert_eq!(runtime.block_on(task).unwrap(), 13);
                "accepted"
            }
            Err(error) => {
                assert_eq!(error.kind(), SpawnErrorKind::Full);
                "Full"
            }
        };
        println!("REHEARSAL submission after waiter wake: {barger}");
        let waiter = runtime.block_on(retry).unwrap();
        assert_eq!(runtime.block_on(waiter).unwrap(), 21);
    }

    let panic = runtime.spawn(async { panic!("rehearsal cause") }).unwrap();
    let error = runtime.block_on(panic).unwrap_err();
    assert_eq!(
        error.into_panic().downcast_ref::<&str>(),
        Some(&"rehearsal cause")
    );
    let (note, observed) = mpsc::channel();
    let guard = DropNote(note);
    let detached = runtime
        .spawn(async move {
            let _guard = guard;
            pending::<()>().await;
        })
        .unwrap();
    drop(detached);
    observed.recv_timeout(LIMIT).unwrap();
    let (note, observed) = mpsc::channel();
    let guard = DropNote(note);
    // The destructor can notify before the detached task returns its seat.
    let pending = runtime
        .block_on(runtime.spawn_wait(async move {
            let _guard = guard;
            pending::<()>().await;
        }))
        .unwrap();
    runtime.shutdown_timeout(LIMIT).unwrap();
    observed.try_recv().unwrap();
    assert!(ritsu::LocalExecutor::new()
        .run_until(pending)
        .unwrap_err()
        .is_cancelled());
    println!("REHEARSAL cleanup, panic cause, drop and external shutdown: passed");
}
