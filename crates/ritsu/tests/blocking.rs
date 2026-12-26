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
