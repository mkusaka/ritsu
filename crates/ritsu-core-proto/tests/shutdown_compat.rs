//! Worker-independent shutdown tests shared with the public runtime.
mod shim;
use ritsu_core_proto::task::{Handle, JoinError};
use shim as ritsu;
use std::{
    future::{pending, Future},
    sync::{mpsc, Arc},
    time::Duration,
};

// No sockets here: avoid the shim's process-wide runtime, which outlives Miri's tests.
struct LocalExecutor;
impl LocalExecutor {
    fn new() -> Self {
        Self
    }
    fn run_until<F: Future>(&self, future: F) -> F::Output {
        ritsu_core_proto::runtime::block_on(future)
    }
}

const SHORT: Duration = Duration::from_millis(5);
fn bounded(body: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        body();
        let _ = done.send(());
    });
    assert_ne!(
        wait.recv_timeout(Duration::from_secs(60)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    worker.join().unwrap();
}

mod runtimes {
    use super::ritsu::Runtime;
    // The prototype has only one scheduler.
    pub fn both() -> [fn(usize, usize) -> std::io::Result<Runtime>; 1] {
        [Runtime::bounded]
    }
}

// In this core refusal is a result of the handle, not of spawn itself.
trait Admission {
    fn unwrap(self) -> Self;
    fn unwrap_err(self) -> JoinError;
}
impl Admission for Handle<()> {
    fn unwrap(self) -> Self {
        self
    }
    fn unwrap_err(self) -> JoinError {
        ritsu_core_proto::runtime::block_on(self).unwrap_err()
    }
}
include!("../../ritsu/tests/cases/shutdown.rs");
