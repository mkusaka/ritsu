//! Fixed worker count and bounded admission for blocking operations.
use crate::channel::{bounded, Sender, TrySendError};
use crate::oneshot::{channel, Receiver};
use std::{
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    thread,
};
include!("blocking_steps.rs");
macro_rules! plain {
    ($item:item) => {
        $item
    };
}
blocking_steps!(plain);

// A panic payload can itself panic on Drop. Limit disposal to one
// attempt so a hostile destructor cannot recursively kill a worker.
fn dispose(value: impl Sized) {
    if let Err(secondary) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
        if !secondary.is::<String>() && !secondary.is::<&'static str>() {
            std::mem::forget(secondary);
        }
    }
}

type Job = Box<dyn FnOnce() + Send>;
pub struct Pool {
    tx: Option<Sender<Job>>,
    workers: Vec<thread::JoinHandle<()>>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Rejected {
    Full,
    Closed,
}

pub(crate) fn isolated<T>(f: impl FnOnce() -> T) -> Result<T, ()> {
    catch_unwind(AssertUnwindSafe(f)).map_err(dispose)
}

impl Pool {
    pub fn new(workers: usize, capacity: usize) -> io::Result<Self> {
        if workers == 0 || capacity == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (tx, rx) = bounded::<Job>(capacity);
        let mut pool = Self {
            tx: Some(tx),
            workers: Vec::new(),
        };
        for i in 0..workers {
            let rx = rx.clone();
            pool.workers.push(
                thread::Builder::new()
                    .name(format!("ritsu-blocking-{i}"))
                    .spawn(move || loop {
                        let next = rx.recv_blocking();
                        let Ok(job) = next else { break };
                        let _ = isolated(job);
                    })?,
            );
        }
        Ok(pool)
    }
    /// A panic closes the receiver. Dropping it discards the eventual output.
    pub fn submit<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Receiver<T>, Rejected> {
        let (job, rx) = pack(f);
        self.tx
            .as_ref()
            .unwrap()
            .try_send(job)
            .map_err(|err| match err {
                TrySendError::Full(_) => Rejected::Full,
                TrySendError::Closed(_) => Rejected::Closed,
            })?;
        Ok(rx)
    }
    /// Wait for queue capacity. Before admission, cancellation drops the
    /// closure. After admission the worker owns it until it returns.
    pub async fn submit_wait<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Receiver<T>, Rejected> {
        let (job, rx) = pack(f);
        self.tx
            .as_ref()
            .unwrap()
            .send(job)
            .await
            .map_err(|_| Rejected::Closed)?;
        Ok(rx)
    }
    pub fn read(
        &self,
        path: std::path::PathBuf,
    ) -> Result<Receiver<io::Result<Vec<u8>>>, Rejected> {
        self.submit(move || std::fs::read(path))
    }
    /// Drain accepted jobs. Call from outside the pool.
    pub fn shutdown(mut self) {
        drop(self.tx.take());
        if self
            .workers
            .iter()
            .any(|h| h.thread().id() == thread::current().id())
        {
            return;
        }
        for h in self.workers.drain(..) {
            let _ = h.join();
        }
    }
}

fn pack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> (Job, Receiver<T>) {
    let (tx, rx) = channel();
    (
        Box::new(move || {
            // Keep the sender outside the job's unwind. Its notification
            // may itself panic when the receiver registered a custom waker.
            match finish_job(tx, catch_unwind(AssertUnwindSafe(f))) {
                Ok((sender, value)) => {
                    let _ = sender.send(value);
                }
                Err((sender, payload)) => {
                    let _ = isolated(|| drop(sender));
                    dispose(payload);
                }
            }
        }),
        rx,
    )
}
