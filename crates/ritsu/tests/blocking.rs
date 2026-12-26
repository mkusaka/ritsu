use ritsu::{blocking::Pool, LocalExecutor};
use std::{
    future::Future,
    panic::panic_any,
    sync::{mpsc, Arc},
    task::{Context, Wake, Waker},
};

struct Hostile;
impl Drop for Hostile {
    fn drop(&mut self) {
        panic!("payload cleanup");
    }
}
struct BrokenWake;
impl Wake for BrokenWake {
    fn wake(self: Arc<Self>) {
        panic!("notification");
    }
}

#[test]
fn notification_and_payload_panics_do_not_kill_worker() {
    let pool = Pool::new(1, 2).unwrap();
    let (go, wait) = mpsc::channel();
    let mut result = Box::pin(
        pool.submit(move || -> usize {
            wait.recv().unwrap();
            panic_any(Hostile)
        })
        .unwrap(),
    );
    let waker = Waker::from(Arc::new(BrokenWake));
    assert!(result
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    let next = pool.submit(|| 42).unwrap();
    go.send(()).unwrap();
    pool.shutdown();
    let ex = LocalExecutor::new();
    assert!(ex.run_until(result).is_err());
    assert_eq!(ex.run_until(next), Ok(42));
}

#[test]
fn discarded_output_can_unwind_before_drain() {
    let pool = Pool::new(1, 2).unwrap();
    let (go, wait) = mpsc::channel();
    drop(
        pool.submit(move || {
            wait.recv().unwrap();
            Hostile
        })
        .unwrap(),
    );
    let next = pool.submit(|| 42).unwrap();
    go.send(()).unwrap();
    pool.shutdown();
    assert_eq!(LocalExecutor::new().run_until(next), Ok(42));
}

#[test]
fn queue_waiter_cancels_before_admission_and_retries_after_drain() {
    let pool = Pool::new(1, 1).unwrap();
    let (go, wait) = mpsc::channel();
    let (start, started) = mpsc::channel();
    let first = pool
        .submit(move || {
            start.send(()).unwrap();
            wait.recv().unwrap()
        })
        .unwrap();
    started.recv().unwrap();
    let second = pool.submit(|| 2).unwrap();
    let token = Arc::new(());
    let capture = token.clone();
    {
        let mut cancelled = std::pin::pin!(pool.submit_wait(move || drop(capture)));
        assert!(cancelled
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(Arc::strong_count(&token), 1);
    let ex = LocalExecutor::new();
    ex.run_until(async {
        let mut third = std::pin::pin!(pool.submit_wait(|| 3));
        assert!(third
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        go.send(1).unwrap();
        let receipt = third.await.unwrap();
        assert_eq!(first.await, Ok(1));
        assert_eq!(second.await, Ok(2));
        assert_eq!(receipt.await, Ok(3));
    });
    pool.shutdown();
}

#[test]
fn abandoned_drain_preserves_admitted_jobs_and_rejects_waiters() {
    let pool = Pool::new(1, 1).unwrap();
    let (started, ready) = mpsc::channel();
    let (go, blocked) = mpsc::channel();
    let first = pool
        .submit(move || {
            started.send(()).unwrap();
            blocked.recv().unwrap()
        })
        .unwrap();
    ready.recv().unwrap();
    let second = pool.submit(|| 2).unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let ex = LocalExecutor::new();
    {
        let mut queued = std::pin::pin!(pool.submit_wait(|| 3));
        let hostile = Waker::from(Arc::new(BrokenWake));
        assert!(queued
            .as_mut()
            .poll(&mut Context::from_waker(&hostile))
            .is_pending());
        {
            let mut drain = std::pin::pin!(pool.drain());
            assert!(drain.as_mut().poll(&mut cx).is_pending());
        }
        let rejected = ex.run_until(queued).unwrap_err();
        assert!(rejected.is_closed());
        assert_eq!(rejected.into_inner()(), 3);
    }
    assert!(pool.submit(|| 4).unwrap_err().is_closed());
    go.send(1).unwrap();
    ex.run_until(pool.drain()).unwrap();
    ex.run_until(pool.drain()).unwrap();
    assert_eq!(ex.run_until(first), Ok(1));
    assert_eq!(ex.run_until(second), Ok(2));
    pool.shutdown();
}

#[test]
fn a_worker_cannot_close_admission_by_waiting_on_itself() {
    let pool = Arc::new(Pool::new(1, 1).unwrap());
    let inside = pool.clone();
    let check = pool
        .submit(move || {
            LocalExecutor::new()
                .run_until(inside.drain())
                .unwrap_err()
                .kind()
        })
        .unwrap();
    let ex = LocalExecutor::new();
    assert_eq!(ex.run_until(check), Ok(std::io::ErrorKind::WouldBlock));
    assert_eq!(ex.run_until(pool.submit(|| 42).unwrap()), Ok(42));
    ex.run_until(pool.drain()).unwrap();
    Arc::try_unwrap(pool).ok().unwrap().shutdown();
}

#[test]
fn drained_filesystem_rejects_new_path_operations() {
    let fs = ritsu::fs::FileSystem::new(1, 1).unwrap();
    let ex = LocalExecutor::new();
    ex.run_until(fs.drain()).unwrap();
    assert_eq!(
        ex.run_until(fs.read("unused")).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    fs.shutdown();
}

#[test]
fn rejected_jobs_return_with_their_captures() {
    use ritsu::blocking::RejectedKind;
    let pool = Pool::new(1, 1).unwrap();
    let (started, ready) = mpsc::channel();
    let (go, blocked) = mpsc::channel::<()>();
    let running = pool
        .submit(move || {
            started.send(()).unwrap();
            blocked.recv().is_err()
        })
        .unwrap();
    ready.recv().unwrap();
    let queued = pool.submit(|| 1).unwrap();
    let token = Arc::new(());
    let capture = token.clone();
    let rejected = pool
        .submit(move || Arc::strong_count(&capture))
        .unwrap_err();
    assert_eq!(rejected.kind(), RejectedKind::Full);
    assert_eq!(Arc::strong_count(&token), 2);
    // A type-erased error must be possible without Debug on the closure.
    let text = (&rejected as &dyn std::error::Error).to_string();
    assert_eq!(text, "the blocking pool is at capacity");
    let job = rejected.into_inner();

    let path = pool.read("Cargo.toml".into()).unwrap_err();
    assert!(path.is_full());
    assert_eq!(path.into_inner(), std::path::Path::new("Cargo.toml"));

    let ex = LocalExecutor::new();
    let mut cx = Context::from_waker(Waker::noop());
    let mut waiting = Box::pin(pool.submit_wait(job));
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    drop(go);
    let result = ex.run_until(waiting).unwrap();
    assert_eq!(ex.run_until(result), Ok(2));
    assert_eq!(Arc::strong_count(&token), 1);
    assert_eq!(ex.run_until(running), Ok(true));
    assert_eq!(ex.run_until(queued), Ok(1));
    pool.shutdown();
}
