//! Optional Linux completion I/O for owned, positional file operations.
//! A dedicated thread drives one ring. No caller-side Tokio runtime is needed.
use crate::oneshot;
use crate::primitives::Semaphore;
use std::{
    fs::File,
    future::Future,
    io,
    pin::Pin,
    sync::{mpsc, Arc},
    task::{Context, Poll},
    thread,
};
use tokio_uring::buf::BoundedBuf;

use crate::files::{checked_buffer, route_buffer, Inbox, Reply, Transfer};
use crate::uring_state::Gate;

/// A completed request returns its original vector, including on syscall error.
/// Only the first `result?` bytes of a read were read from the file.
#[derive(Debug)]
pub struct Completion {
    pub result: io::Result<usize>,
    pub buffer: Vec<u8>,
}

/// Submission did not transfer ownership to the worker.
#[derive(Debug)]
pub struct Rejected {
    pub error: io::Error,
    pub file: File,
    pub buffer: Vec<u8>,
}

/// The outer error reports driver loss. Inspect [Completion::result] for I/O errors.
#[must_use = "dropping an operation requests cancellation before submission"]
pub struct Operation {
    gate: Arc<Gate>,
    response: oneshot::Receiver<Completion>,
}

impl Operation {
    /// True only when this call prevented the worker from starting the request.
    /// Once started, a write can still take effect even after the handle is dropped.
    pub fn cancel(&self) -> bool {
        self.gate.cancel()
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Future for Operation {
    type Output = io::Result<Completion>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.response)
            .poll(cx)
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "io_uring worker stopped"))
    }
}

enum Kind {
    Read,
    Write,
}

struct Request {
    kind: Kind,
    file: File,
    offset: u64,
    buffer: Vec<u8>,
    reply: Reply<Completion>,
}

impl Request {
    async fn execute(self) {
        let Self {
            kind,
            file,
            offset,
            buffer,
            reply,
        } = self;
        let (buffer, result) =
            match route_buffer(reply.start(), matches!(kind, Kind::Write), buffer) {
                Transfer::Cancelled(buffer) => {
                    drop(file);
                    (buffer, Err(io::ErrorKind::Interrupted.into()))
                }
                Transfer::Empty(buffer) => {
                    drop(file);
                    (buffer, Ok(0))
                }
                Transfer::Read(buffer, len) => {
                    let file = tokio_uring::fs::File::from_std(file);
                    let (result, slice) = file.read_at(buffer.slice(..len), offset).await;
                    let closed = file.close().await;
                    (slice.into_inner(), result.and_then(|n| closed.map(|()| n)))
                }
                Transfer::Write(buffer) => {
                    let file = tokio_uring::fs::File::from_std(file);
                    let (result, buffer) = file.write_at(buffer, offset).submit().await;
                    let closed = file.close().await;
                    (buffer, result.and_then(|n| closed.map(|()| n)))
                }
            };
        let (buffer, result) = checked_buffer(buffer, result, io::ErrorKind::InvalidData.into());
        reply.complete(Completion { result, buffer });
    }
}

/// Cloneable submission endpoint. Closing the driver invalidates all handles.
#[derive(Clone)]
pub struct Handle {
    tx: crate::channel::Sender<Request>,
    permits: Arc<Semaphore>,
}

impl Handle {
    fn pair(capacity: usize) -> (Self, Arc<Inbox<Request>>) {
        let (tx, rx) = crate::channel::bounded(capacity);
        (
            Self {
                tx,
                permits: Arc::new(Semaphore::new(capacity)),
            },
            Arc::new(Inbox(rx)),
        )
    }

    /// Read up to buffer.len() bytes. Use a file opened for reading.
    pub fn read_at(&self, file: File, buffer: Vec<u8>, offset: u64) -> Result<Operation, Rejected> {
        self.submit(Kind::Read, file, buffer, offset)
    }

    /// Issue one positional write. Handle short writes and avoid append mode.
    pub fn write_at(
        &self,
        file: File,
        buffer: Vec<u8>,
        offset: u64,
    ) -> Result<Operation, Rejected> {
        self.submit(Kind::Write, file, buffer, offset)
    }

    fn submit(
        &self,
        kind: Kind,
        file: File,
        buffer: Vec<u8>,
        offset: u64,
    ) -> Result<Operation, Rejected> {
        if offset > i64::MAX as u64 || buffer.len() > i32::MAX as usize {
            return Err(Rejected {
                error: io::ErrorKind::InvalidInput.into(),
                file,
                buffer,
            });
        }
        let Some(permit) = self.permits.try_acquire() else {
            let reason = if self.tx.is_closed() {
                io::ErrorKind::BrokenPipe
            } else {
                io::ErrorKind::WouldBlock
            };
            return Err(Rejected {
                error: reason.into(),
                file,
                buffer,
            });
        };
        let (response, rx) = oneshot::channel();
        let gate = Arc::new(Gate::new());
        let request = Request {
            kind,
            file,
            buffer,
            offset,
            reply: Reply::new(gate.clone(), permit, response),
        };
        self.tx.try_send(request).map_err(|err| {
            let reason = if err.is_closed() {
                io::ErrorKind::BrokenPipe
            } else {
                io::ErrorKind::WouldBlock
            };
            let Request { file, buffer, .. } = err.into_inner();
            Rejected {
                error: reason.into(),
                file,
                buffer,
            }
        })?;
        Ok(Operation { gate, response: rx })
    }
}

/// One ring, with a bounded number of queued and running requests.
pub struct Driver {
    handle: Handle,
    worker: Option<thread::JoinHandle<io::Result<()>>>,
}

impl Driver {
    /// Start a dedicated ring owner. Accepts 1 to 256 outstanding operations.
    /// Returns the OS setup error on a restricted or unsupported host.
    pub fn new(capacity: usize) -> io::Result<Self> {
        if !(1..=256).contains(&capacity) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (handle, rx) = Handle::pair(capacity);
        let (started, ready) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("ritsu-uring".into())
            .spawn(move || {
                let depth = capacity.max(8).next_power_of_two() as u32;
                // Probe before tokio-uring constructs its reactor. Restricted hosts
                // can reject setup, and 0.5.0 leaks the reactor on this error path.
                drop(tokio_uring::uring_builder().build(depth)?);
                let rt = tokio_uring::Runtime::new(tokio_uring::builder().entries(depth))?;
                if started.send(()).is_err() {
                    return Ok(());
                }
                rt.block_on(async move {
                    let mut workers = Vec::with_capacity(capacity);
                    for _ in 0..capacity {
                        let inbox = rx.clone();
                        workers.push(tokio_uring::spawn(async move {
                            while let Ok(request) = inbox.recv().await {
                                request.execute().await;
                            }
                        }));
                    }
                    drop(rx);
                    let mut failed = false;
                    for worker in workers {
                        failed |= worker.await.is_err();
                    }
                    if failed {
                        Err(io::Error::other("io_uring task failed"))
                    } else {
                        Ok(())
                    }
                })
            })?;
        if ready.recv().is_err() {
            worker
                .join()
                .map_err(|_| io::Error::other("io_uring setup panicked"))??;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(Self {
            handle,
            worker: Some(worker),
        })
    }

    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }

    /// Close admission, drain accepted operations and join the worker.
    /// Call from outside the ring thread. Drop closes without joining.
    pub fn shutdown(mut self) -> io::Result<()> {
        self.handle.tx.close();
        let worker = self.worker.take().unwrap();
        if worker.thread().id() == thread::current().id() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "cannot join the ring owner from itself",
            ));
        }
        worker
            .join()
            .map_err(|_| io::Error::other("io_uring worker panicked"))?
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.handle.tx.close();
    }
}

impl std::ops::Deref for Driver {
    type Target = Handle;
    fn deref(&self) -> &Handle {
        &self.handle
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalExecutor;

    fn file() -> File {
        File::open("/dev/null").unwrap()
    }

    #[test]
    fn admission_retains_permit_until_cancel_is_processed() {
        let (handle, inbox) = Handle::pair(1);
        let operation = handle.read_at(file(), vec![123], 0).unwrap();
        let request = inbox.try_recv().unwrap();
        assert!(operation.cancel());
        assert!(!operation.cancel());
        let rejected = handle.read_at(file(), vec![42], 0).err().unwrap();
        assert_eq!(rejected.error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(rejected.buffer, [42]);
        let ex = LocalExecutor::new();
        ex.run_until(request.execute());
        let done = ex.run_until(operation).unwrap();
        assert_eq!(done.result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(done.buffer, [123]);
        let retry = handle.read_at(rejected.file, rejected.buffer, 0).unwrap();
        drop(retry);
        ex.run_until(inbox.try_recv().unwrap().execute());
        assert_eq!(handle.permits.available_permits(), 1);
    }

    #[test]
    fn invalid_offset_closed_inbox_and_worker_loss_recover() {
        let (handle, inbox) = Handle::pair(1);
        let invalid = handle.read_at(file(), vec![42], u64::MAX).err().unwrap();
        assert_eq!(invalid.error.kind(), io::ErrorKind::InvalidInput);
        let op = handle.write_at(invalid.file, invalid.buffer, 0).unwrap();
        drop(inbox.try_recv().unwrap());
        assert_eq!(
            LocalExecutor::new().run_until(op).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        drop(inbox);
        let rejected = handle.write_at(file(), vec![99], 0).err().unwrap();
        assert_eq!(rejected.error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(rejected.buffer, [99]);
    }

    #[test]
    fn last_consumer_loss_releases_claimed_and_queued_work_with_live_producer() {
        let (handle, inbox) = Handle::pair(3);
        let claimed = handle.read_at(file(), vec![1], 0).unwrap();
        let queued = handle.read_at(file(), vec![2], 0).unwrap();
        let cancelled = handle.write_at(file(), vec![3], 0).unwrap();
        assert!(cancelled.cancel());
        let other = inbox.clone();
        drop(inbox);
        let request = other.try_recv().unwrap();
        assert!(request.reply.start());
        assert_eq!(handle.permits.available_permits(), 0);
        // Simulate the ring task vanishing during a pending operation.
        drop(request);
        assert_eq!(handle.permits.available_permits(), 1);
        drop(other);
        assert_eq!(handle.permits.available_permits(), 3);
        assert!(handle.tx.is_closed());
        let ex = LocalExecutor::new();
        for operation in [claimed, queued, cancelled] {
            assert!(!operation.cancel());
            assert_eq!(
                ex.run_until(operation).unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
        }
        assert_eq!(
            handle.read_at(file(), vec![4], 0).err().unwrap().buffer,
            [4]
        );
    }
}
