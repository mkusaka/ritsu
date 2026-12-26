//! Owned positional file operations with explicit backend selection.
//! Backend selection happens before admission. A failed write is never replayed.
use crate::oneshot;
use crate::primitives::{OwnedPermit, Semaphore};
use std::{
    fs::File,
    future::Future,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    thread,
};

use crate::uring_state::Gate;

include!("files_policy.rs");
macro_rules! items {
    ($($i:item)*) => { $($i)* };
}
file_policy!(items);
include!("submission_steps.rs");
submission_bounds!(items);
include!("buffer_steps.rs");
buffer_steps!(items);

fn initialized(buffer: &impl AsRef<[u8]>) -> usize {
    buffer.as_ref().len()
}

// The permit is part of the kernel-visible owner, never the observer.
// Keeping the two variants closed prevents arbitrary AsRef implementations
// from supplying unstable storage to the SQ.
pub(crate) enum Storage {
    Plain(Vec<u8>),
    Pooled(crate::io::OwnedBuffer),
}
impl AsRef<[u8]> for Storage {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Plain(v) => v,
            Self::Pooled(v) => v,
        }
    }
}
impl std::ops::Deref for Storage {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_ref()
    }
}
impl std::ops::DerefMut for Storage {
    fn deref_mut(&mut self) -> &mut [u8] {
        match self {
            Self::Plain(v) => v,
            Self::Pooled(v) => v,
        }
    }
}

pub(crate) trait Pack: Sized {
    fn pack(self) -> Storage;
    fn unpack(storage: Storage) -> Self;
}
#[cfg(all(target_os = "linux", feature = "uring"))]
impl Pack for Storage {
    fn pack(self) -> Storage {
        self
    }
    fn unpack(storage: Storage) -> Self {
        storage
    }
}
impl Pack for Vec<u8> {
    fn pack(self) -> Storage {
        Storage::Plain(self)
    }
    fn unpack(storage: Storage) -> Self {
        let Storage::Plain(v) = storage else {
            unreachable!("private request type")
        };
        v
    }
}
impl Pack for crate::io::OwnedBuffer {
    fn pack(self) -> Storage {
        Storage::Pooled(self)
    }
    fn unpack(storage: Storage) -> Self {
        let Storage::Pooled(v) = storage else {
            unreachable!("private request type")
        };
        v
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Native,
    Blocking,
    Manual,
}

/// Rejection transfers both resources back without dispatch.
#[derive(Debug)]
pub struct Rejected<B = Vec<u8>> {
    pub error: io::Error,
    pub file: File,
    pub buffer: B,
}

/// The buffer is returned even for short operations, errors and cancellation.
#[derive(Debug)]
pub struct Completion<B = Vec<u8>> {
    pub result: io::Result<usize>,
    pub buffer: B,
}

enum Pending {
    Queued(Arc<Gate>, oneshot::Receiver<Completion<Storage>>),
    #[cfg(all(target_os = "linux", feature = "uring"))]
    Native(crate::uring::Operation<Storage>),
}

/// The outer error reports driver loss. Inspect the inner operation result too.
#[must_use = "dropping a file operation requests cancellation"]
pub struct Operation<B = Vec<u8>>(Pending, std::marker::PhantomData<fn() -> B>);
impl<B> Operation<B> {
    /// True only when this call won the race against dispatch.
    pub fn cancel(&self) -> bool {
        match &self.0 {
            Pending::Queued(gate, _) => gate.cancel(),
            #[cfg(all(target_os = "linux", feature = "uring"))]
            Pending::Native(op) => op.cancel(),
        }
    }
}
impl<B> Drop for Operation<B> {
    fn drop(&mut self) {
        // Native operations implement their own cancellation on drop.
        match &self.0 {
            Pending::Queued(gate, _) => {
                gate.cancel();
            }
            #[cfg(all(target_os = "linux", feature = "uring"))]
            Pending::Native(_) => {}
        }
    }
}
impl<B: Pack> Future for Operation<B> {
    type Output = io::Result<Completion<B>>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match &mut self.0 {
            Pending::Queued(_, rx) => Pin::new(rx)
                .poll(cx)
                .map_ok(|c| Completion {
                    result: c.result,
                    buffer: B::unpack(c.buffer),
                })
                .map_err(|_| io::ErrorKind::BrokenPipe.into()),
            #[cfg(all(target_os = "linux", feature = "uring"))]
            Pending::Native(op) => Pin::new(op).poll(cx).map_ok(|c| Completion {
                result: c.result,
                buffer: B::unpack(c.buffer),
            }),
        }
    }
}

// Seal admission before discarding queued requests. Surviving handles
// must observe closure even on worker unwind or cancellation.
pub(crate) struct Inbox<T>(pub(crate) crate::channel::Receiver<T>);

impl<T> std::ops::Deref for Inbox<T> {
    type Target = crate::channel::Receiver<T>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> Drop for Inbox<T> {
    fn drop(&mut self) {
        self.0.close();
        while let Ok(request) = self.0.try_recv() {
            isolate(|| drop(request));
        }
    }
}

struct Retirement(Option<Arc<Gate>>);
impl Drop for Retirement {
    fn drop(&mut self) {
        if let Some(gate) = self.0.take() {
            gate.lose();
        }
    }
}

// Never allow an observer callback to terminate the worker or prevent
// another queued request from retiring. Internal invariants stay outside.
pub(crate) fn isolate(f: impl FnOnce()) {
    let _ = crate::blocking::isolated(f);
}
struct Receipt<T>(Option<oneshot::Sender<T>>);
impl<T> Drop for Receipt<T> {
    fn drop(&mut self) {
        if let Some(response) = self.0.take() {
            isolate(|| drop(response));
        }
    }
}

// Field order is intentional. On loss, seal the gate and release capacity
// before sender destruction wakes the observer. On success, publish last.
pub(crate) struct Reply<T> {
    retirement: Retirement,
    permit: OwnedPermit,
    response: Receipt<T>,
}
impl<T> Reply<T> {
    pub(crate) fn new(gate: Arc<Gate>, permit: OwnedPermit, response: oneshot::Sender<T>) -> Self {
        Self {
            retirement: Retirement(Some(gate)),
            permit,
            response: Receipt(Some(response)),
        }
    }
    pub(crate) fn start(&self) -> bool {
        self.retirement.0.as_ref().unwrap().start()
    }
    pub(crate) fn complete(mut self, value: T) {
        assert!(self.retirement.0.take().unwrap().finish());
        drop(self.permit);
        let response = self.response.0.take().unwrap();
        isolate(|| drop(response.send(value)));
    }
}

struct Request {
    file: File,
    buffer: Storage,
    offset: u64,
    write: bool,
    reply: Reply<Completion<Storage>>,
}

impl Request {
    fn execute(self) {
        let Self {
            file,
            buffer,
            offset,
            write,
            reply,
        } = self;
        let (buffer, result) = match route_buffer(reply.start(), write, buffer) {
            Transfer::Cancelled(buffer) => (buffer, Err(io::ErrorKind::Interrupted.into())),
            Transfer::Empty(buffer) => (buffer, Ok(0)),
            Transfer::Read(mut buffer, len) => {
                let result = positional(&file, &mut buffer[..len], offset, false);
                (buffer, result)
            }
            Transfer::Write(mut buffer) => {
                let result = positional(&file, &mut buffer, offset, true);
                (buffer, result)
            }
        };
        let buffer = crate::fs::release_descriptor(file, buffer);
        let (buffer, result) = checked_buffer(buffer, result, io::ErrorKind::InvalidData.into());
        reply.complete(Completion { result, buffer });
    }
}

#[cfg(unix)]
fn positional(f: &File, b: &mut [u8], offset: u64, write: bool) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    if write {
        f.write_at(b, offset)
    } else {
        f.read_at(b, offset)
    }
}
#[cfg(windows)]
fn positional(f: &File, b: &mut [u8], offset: u64, write: bool) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;
    if write {
        f.seek_write(b, offset)
    } else {
        f.seek_read(b, offset)
    }
}
#[cfg(not(any(unix, windows)))]
fn positional(_: &File, _: &mut [u8], _: u64, _: bool) -> io::Result<usize> {
    Err(io::ErrorKind::Unsupported.into())
}

#[derive(Clone)]
enum Route {
    Queue(crate::channel::Sender<Request>, Arc<Semaphore>),
    #[cfg(all(target_os = "linux", feature = "uring"))]
    Native(crate::uring::Handle),
}

/// Cloneable producer. Explicit shutdown closes admission for every producer.
#[derive(Clone)]
pub struct Handle(Route);
impl Handle {
    /// Request at most buffer.len() bytes. Inspect the returned byte count.
    pub fn read_at(&self, file: File, buffer: Vec<u8>, offset: u64) -> Result<Operation, Rejected> {
        self.submit(file, buffer, offset, false)
    }
    /// Issue one write. Use regular files opened without append mode.
    pub fn write_at(
        &self,
        file: File,
        buffer: Vec<u8>,
        offset: u64,
    ) -> Result<Operation, Rejected> {
        self.submit(file, buffer, offset, true)
    }
    /// Read into a checked-out buffer, retaining its permit until physical retirement.
    pub fn read_pooled(
        &self,
        file: File,
        buffer: crate::io::OwnedBuffer,
        offset: u64,
    ) -> Result<Operation<crate::io::OwnedBuffer>, Rejected<crate::io::OwnedBuffer>> {
        self.submit(file, buffer, offset, false)
    }
    /// Issue one write. Use regular files opened without append mode.
    pub fn write_pooled(
        &self,
        file: File,
        buffer: crate::io::OwnedBuffer,
        offset: u64,
    ) -> Result<Operation<crate::io::OwnedBuffer>, Rejected<crate::io::OwnedBuffer>> {
        self.submit(file, buffer, offset, true)
    }
    pub(crate) fn submit<B: Pack>(
        &self,
        file: File,
        buffer: B,
        offset: u64,
        write: bool,
    ) -> Result<Operation<B>, Rejected<B>> {
        let buffer = buffer.pack();
        let (tx, permits) = match &self.0 {
            Route::Queue(tx, permits) => (tx, permits),
            #[cfg(all(target_os = "linux", feature = "uring"))]
            Route::Native(driver) => {
                return driver
                    .submit_storage(file, buffer, offset, write)
                    .map(|op| Operation(Pending::Native(op), std::marker::PhantomData))
                    .map_err(|r| Rejected {
                        error: r.error,
                        file: r.file,
                        buffer: B::unpack(r.buffer),
                    });
            }
        };
        if !supported(offset, buffer.len()) {
            return Err(Rejected {
                error: io::ErrorKind::InvalidInput.into(),
                file,
                buffer: B::unpack(buffer),
            });
        }
        let Some(permit) = permits.try_acquire() else {
            let kind = if tx.is_closed() {
                io::ErrorKind::BrokenPipe
            } else {
                io::ErrorKind::WouldBlock
            };
            return Err(Rejected {
                error: kind.into(),
                file,
                buffer: B::unpack(buffer),
            });
        };
        let gate = Arc::new(Gate::new());
        let (response, rx) = oneshot::channel();
        tx.try_send(Request {
            file,
            buffer,
            offset,
            write,
            reply: Reply::new(gate.clone(), permit, response),
        })
        .map_err(|e| {
            let kind = if e.is_closed() {
                io::ErrorKind::BrokenPipe
            } else {
                io::ErrorKind::WouldBlock
            };
            let Request { file, buffer, .. } = e.into_inner();
            Rejected {
                error: kind.into(),
                file,
                buffer: B::unpack(buffer),
            }
        })?;
        Ok(Operation(
            Pending::Queued(gate, rx),
            std::marker::PhantomData,
        ))
    }
}

// Check every poll. A waiter can migrate after subscribing, including
// into a callback on the very thread whose exit it awaits.
pub(crate) async fn guarded_drain(
    blocked: impl Fn() -> bool,
    wait: impl Future<Output = io::Result<()>>,
) -> io::Result<()> {
    let mut wait = std::pin::pin!(wait);
    std::future::poll_fn(|cx| {
        if blocked() {
            Poll::Ready(Err(io::ErrorKind::WouldBlock.into()))
        } else {
            wait.as_mut().poll(cx)
        }
    })
    .await
}

struct BlockingGroup {
    remaining: crate::sync::InlineLatch,
    failed: std::sync::atomic::AtomicBool,
}

struct FileWorker(Arc<BlockingGroup>);

impl Drop for FileWorker {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0
                .failed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        // Observer callbacks may panic even during worker unwind.
        isolate(|| {
            self.0.remaining.count_down();
        });
    }
}

enum Owner {
    Manual(Arc<Inbox<Request>>),
    Blocking(Vec<thread::JoinHandle<()>>, Arc<BlockingGroup>),
    #[cfg(all(target_os = "linux", feature = "uring"))]
    Native(Option<crate::uring::Driver>),
}

/// Bounded service for regular files. Always call shutdown to wait for cleanup.
pub struct Driver {
    handle: Handle,
    owner: Owner,
}

impl Driver {
    /// Capacity bounds queued plus running operations, from 1 to 256.
    pub fn new(policy: Policy, capacity: usize) -> io::Result<Self> {
        if !(1..=256).contains(&capacity) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if matches!(policy, Policy::Auto | Policy::Native) {
            match Self::native(capacity) {
                Ok(driver) => return Ok(driver),
                Err(e) => {
                    let unavailable = matches!(
                        e.kind(),
                        io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied
                    ) || (cfg!(target_os = "linux")
                        && e.raw_os_error() == Some(38));
                    if !fallback(policy, unavailable) {
                        return Err(e);
                    }
                }
            }
        }
        let (tx, rx) = crate::channel::bounded::<Request>(capacity);
        let handle = Handle(Route::Queue(tx, Arc::new(Semaphore::new(capacity))));
        let rx = Arc::new(Inbox(rx));
        let owner = if policy == Policy::Manual {
            Owner::Manual(rx)
        } else {
            let mut workers = Vec::new();
            let count = capacity.min(4);
            let group = Arc::new(BlockingGroup {
                remaining: crate::sync::InlineLatch::new(count),
                failed: std::sync::atomic::AtomicBool::new(false),
            });
            for id in 0..count {
                let worker = FileWorker(group.clone());
                let inbox = rx.clone();
                workers.push(
                    thread::Builder::new()
                        .name(format!("ritsu-file-{id}"))
                        .spawn(move || {
                            // Release this receiver reference before advertising exit.
                            let _worker = worker;
                            let inbox = inbox;
                            while let Ok(request) = inbox.recv_blocking() {
                                request.execute();
                            }
                        })?,
                );
            }
            Owner::Blocking(workers, group)
        };
        Ok(Self { handle, owner })
    }

    #[cfg(all(target_os = "linux", feature = "uring"))]
    fn native(capacity: usize) -> io::Result<Self> {
        crate::uring::Driver::new(capacity).map(Self::from_native)
    }

    /// Use an already configured native owner without changing its capacity,
    /// stall policy, outstanding jobs or recovery monitor. No fallback occurs.
    #[cfg(all(target_os = "linux", feature = "uring"))]
    pub fn from_native(ring: crate::uring::Driver) -> Self {
        Self {
            handle: Handle(Route::Native(ring.handle())),
            owner: Owner::Native(Some(ring)),
        }
    }
    #[cfg(not(all(target_os = "linux", feature = "uring")))]
    fn native(_: usize) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// A detached recovery monitor is available only on the native backend.
    #[cfg(all(target_os = "linux", feature = "uring"))]
    pub fn recovery(&self) -> Option<crate::uring::Recovery> {
        match &self.owner {
            Owner::Native(Some(ring)) => Some(ring.recovery()),
            _ => None,
        }
    }

    pub fn backend(&self) -> Backend {
        match self.owner {
            Owner::Manual(_) => Backend::Manual,
            Owner::Blocking(..) => Backend::Blocking,
            #[cfg(all(target_os = "linux", feature = "uring"))]
            Owner::Native(_) => Backend::Native,
        }
    }
    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }

    /// Perform one real synchronous request on the manual owner.
    pub fn step(&mut self) -> io::Result<bool> {
        let Owner::Manual(rx) = &self.owner else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        if let Ok(job) = rx.try_recv() {
            job.execute();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn close(&self) {
        match &self.handle.0 {
            Route::Queue(tx, _) => {
                tx.close();
            }
            #[cfg(all(target_os = "linux", feature = "uring"))]
            Route::Native(_) => {}
        }
    }

    /// Close admission and wait asynchronously for all owner loops.
    /// Native owners also wait for any reported recovery. Cancellation
    /// leaves the service closed and another caller can resume waiting.
    /// Use [Self::shutdown] for thread joins. Manual drivers return
    /// Unsupported without closing because they need a synchronous caller.
    /// Polling from a worker needed for completion returns WouldBlock.
    pub async fn drain(&self) -> io::Result<()> {
        match &self.owner {
            Owner::Manual(_) => Err(io::ErrorKind::Unsupported.into()),
            Owner::Blocking(workers, group) => {
                guarded_drain(
                    || {
                        let me = thread::current().id();
                        workers.iter().any(|h| h.thread().id() == me)
                    },
                    async {
                        self.close();
                        group.remaining.wait().await;
                        if group.failed.load(std::sync::atomic::Ordering::Acquire) {
                            return Err(io::Error::other("file worker panicked"));
                        }
                        Ok(())
                    },
                )
                .await
            }
            #[cfg(all(target_os = "linux", feature = "uring"))]
            Owner::Native(ring) => ring.as_ref().unwrap().drain().await,
        }
    }

    /// Drain accepted work and join workers. Call outside the driver.
    pub fn shutdown(mut self) -> io::Result<()> {
        self.close();
        match &mut self.owner {
            Owner::Manual(rx) => {
                while let Ok(job) = rx.try_recv() {
                    job.execute();
                }
                Ok(())
            }
            Owner::Blocking(workers, _) => {
                if workers
                    .iter()
                    .any(|h| h.thread().id() == thread::current().id())
                {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                let mut failed = false;
                for worker in workers.drain(..) {
                    failed |= worker.join().is_err();
                }
                if failed {
                    Err(io::Error::other("file worker panicked"))
                } else {
                    Ok(())
                }
            }
            #[cfg(all(target_os = "linux", feature = "uring"))]
            Owner::Native(ring) => ring.take().unwrap().shutdown(),
        }
    }
}
impl Drop for Driver {
    fn drop(&mut self) {
        self.close();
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
    use super::checked_buffer;

    #[test]
    fn migration_to_owner_drops_the_wait_before_repoll() {
        use super::*;
        use std::task::Waker;
        let owner = thread::current().id();
        let latch = crate::sync::InlineLatch::new(1);
        let mut wait = std::pin::pin!(guarded_drain(|| thread::current().id() == owner, async {
            latch.wait().await;
            Ok(())
        },));
        thread::scope(|s| {
            let mut other = wait.as_mut();
            s.spawn(move || {
                assert!(other
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
            });
        });
        let result = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        assert!(matches!(result, Poll::Ready(Err(e)) if e.kind()==io::ErrorKind::WouldBlock));
        assert_eq!(latch.remaining(), 1);
        assert!(latch.count_down());
    }

    #[test]
    fn expired_drain_removes_only_its_listener() {
        use super::*;
        use std::task::Waker;
        let (tx, rx) = crate::channel::bounded(1);
        let group = Arc::new(BlockingGroup {
            remaining: crate::sync::InlineLatch::new(1),
            failed: std::sync::atomic::AtomicBool::new(false),
        });
        let worker = FileWorker(group.clone());
        let driver = Driver {
            handle: Handle(Route::Queue(tx, Arc::new(Semaphore::new(1)))),
            owner: Owner::Blocking(Vec::new(), group.clone()),
        };
        let ex = crate::LocalExecutor::new();
        let mut surviving = std::pin::pin!(driver.drain());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(surviving.as_mut().poll(&mut cx).is_pending());
        assert!(rx.is_closed());
        assert!(ex
            .run_until(crate::io::timeout(
                std::time::Duration::ZERO,
                driver.drain()
            ))
            .is_err());
        assert_eq!(group.remaining.remaining(), 1);
        assert!(surviving.as_mut().poll(&mut cx).is_pending());
        drop(rx);
        drop(worker);
        assert!(matches!(
            surviving.as_mut().poll(&mut cx),
            Poll::Ready(Ok(()))
        ));
        ex.run_until(driver.drain()).unwrap();
    }

    #[test]
    fn failed_worker_sets_error_before_last_drain_wake() {
        use super::*;
        use std::sync::atomic::{AtomicBool, Ordering};
        let group = Arc::new(BlockingGroup {
            remaining: crate::sync::InlineLatch::new(2),
            failed: AtomicBool::new(false),
        });
        let error = FileWorker(group.clone());
        let survivor = FileWorker(group.clone());
        let task = thread::spawn(move || {
            let _worker = error;
            panic!("synthetic worker exit");
        });
        assert!(task.join().is_err());
        assert!(group.failed.load(Ordering::Acquire));
        assert_eq!(group.remaining.remaining(), 1);
        drop(survivor);
        crate::LocalExecutor::new().run_until(group.remaining.wait());
        assert_eq!(group.remaining.remaining(), 0);
    }

    #[test]
    fn malformed_count_never_exposes_spare_capacity_as_initialized() {
        let mut bytes = Vec::with_capacity(128);
        bytes.extend_from_slice(b"abc");
        let ptr = bytes.as_ptr();
        let (bytes, outcome) = checked_buffer(bytes, Ok(4), "invalid");
        assert_eq!(outcome, Err("invalid"));
        assert_eq!(bytes.as_ptr(), ptr);
        assert_eq!(bytes, b"abc");
        let (bytes, outcome) = checked_buffer(bytes, Err("syscall"), "invalid");
        assert_eq!(outcome, Err("syscall"));
        let (bytes, outcome) = checked_buffer(bytes, Ok(3), "invalid");
        assert_eq!(outcome, Ok(3));
        assert_eq!(bytes.as_ptr(), ptr);
    }
}
