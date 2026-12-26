//! Fixed worker count and bounded admission for blocking operations.
use crate::oneshot::{channel, Receiver};
use std::{
    io,
    sync::{
        mpsc::{sync_channel, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread,
};

type Job = Box<dyn FnOnce() + Send>;
pub struct Pool {
    tx: Option<SyncSender<Job>>,
    workers: Vec<thread::JoinHandle<()>>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Rejected {
    Full,
    Closed,
}

impl Pool {
    pub fn new(workers: usize, capacity: usize) -> io::Result<Self> {
        if workers == 0 || capacity == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (tx, rx) = sync_channel::<Job>(capacity);
        let rx = Arc::new(Mutex::new(rx));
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
                        let next = rx.lock().unwrap().recv();
                        let Ok(job) = next else { break };
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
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
        let (tx, rx) = channel();
        self.tx
            .as_ref()
            .unwrap()
            .try_send(Box::new(move || {
                let _ = tx.send(f());
            }))
            .map_err(|err| match err {
                TrySendError::Full(_) => Rejected::Full,
                TrySendError::Disconnected(_) => Rejected::Closed,
            })?;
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
