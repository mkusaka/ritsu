//! Optional Linux completion I/O for owned, positional file operations.
//! A dedicated thread drives one ring. No caller-side Tokio runtime is needed.
use crate::channel::oneshot;
use crate::files::supported;
use crate::primitives::Semaphore;
use std::{
    fs::File,
    future::Future,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    thread,
};
include!("report_steps.rs");
macro_rules! report_item {
    ($item:item) => {
        $item
    };
}
report_steps!(report_item);
partition_steps!(report_item);
#[path = "scan_steps.rs"]
mod scan_steps;
use scan_steps::next_scan;
#[path = "exit_steps.rs"]
mod exit_steps;
use exit_steps::{exit_signal, self_wait};
mod budget;
mod operations;
mod owner;
use std::sync::atomic;
mod wake;

#[derive(Default)]
struct Wake {
    sleep: wake::Sleep,
    fd: Option<std::os::fd::OwnedFd>,
}

impl Wake {
    fn signal(&self) {
        let Some(fd) = &self.fd else { return };
        if self.sleep.take() {
            // EAGAIN means a previous signal already makes the fd readable.
            while rustix::io::write(fd, &1u64.to_ne_bytes()) == Err(rustix::io::Errno::INTR) {}
        }
    }
}
#[cfg(all(test, not(miri)))]
mod refill_tests;
pub use budget::RingBudget;

use crate::files::{checked_buffer, route_buffer, Inbox, Pack, Reply, Storage, Transfer};
use crate::uring_state::Gate;

/// A completed request returns its original vector, including on syscall error.
/// Only the first `result?` bytes of a read were read from the file.
#[derive(Debug)]
pub struct Completion<B = Vec<u8>> {
    /// The number of bytes transferred, which can be short. A cancelled operation
    /// reports `Interrupted`.
    pub result: io::Result<usize>,
    /// The buffer passed in.
    pub buffer: B,
}

/// Submission did not transfer ownership to the worker.
/// Debug does not print the buffer.
pub struct Rejected<B = Vec<u8>> {
    /// `WouldBlock` at capacity, `BrokenPipe` after closing, or `InvalidInput` for
    /// an offset above `i64::MAX` or a buffer longer than `i32::MAX`.
    pub error: io::Error,
    /// The file passed in.
    pub file: File,
    /// The buffer passed in, unchanged.
    pub buffer: B,
}

impl<B> std::fmt::Debug for Rejected<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rejected")
            .field("error", &self.error)
            .field("file", &self.file)
            .finish_non_exhaustive()
    }
}
impl<B> std::fmt::Display for Rejected<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "file operation was not accepted: {}", self.error)
    }
}
impl<B: std::fmt::Debug> std::error::Error for Rejected<B> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// The outer error reports driver loss. Inspect [Completion::result] for I/O errors.
#[must_use = "dropping an operation requests cancellation before submission"]
pub struct Operation<B = Vec<u8>> {
    marker: std::marker::PhantomData<fn() -> B>,
    gate: Arc<Gate>,
    response: oneshot::Receiver<Completion<Storage>>,
}

impl<B> Operation<B> {
    /// True only when this call prevented the worker from starting the request.
    /// Once started, a write can still take effect even after the handle is dropped.
    pub fn cancel(&self) -> bool {
        self.gate.cancel()
    }
}

impl<B> Drop for Operation<B> {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl<B: Pack> Future for Operation<B> {
    type Output = io::Result<Completion<B>>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.response)
            .poll(cx)
            .map_ok(|c| Completion {
                result: c.result,
                buffer: B::unpack(c.buffer),
            })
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
    buffer: Storage,
    reply: Reply<Completion<Storage>>,
}

/// Cloneable submission endpoint. Closing the driver invalidates all handles.
#[derive(Clone)]
pub struct Handle {
    tx: crate::channel::Sender<Request>,
    permits: Arc<Semaphore>,
    wake: Arc<Wake>,
}

impl Handle {
    fn pair(capacity: usize) -> (Self, Inbox<Request>) {
        let (tx, rx) = crate::channel::bounded(capacity);
        (
            Self {
                tx,
                permits: Arc::new(Semaphore::new(capacity)),
                wake: Arc::default(),
            },
            Inbox(rx),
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

    /// Read into a checked-out buffer, retaining its permit until physical retirement.
    pub fn read_pooled(
        &self,
        file: File,
        buffer: crate::io::OwnedBuffer,
        offset: u64,
    ) -> Result<Operation<crate::io::OwnedBuffer>, Rejected<crate::io::OwnedBuffer>> {
        self.submit(Kind::Read, file, buffer, offset)
    }

    /// Issue one positional write. Handle short writes and avoid append mode.
    pub fn write_pooled(
        &self,
        file: File,
        buffer: crate::io::OwnedBuffer,
        offset: u64,
    ) -> Result<Operation<crate::io::OwnedBuffer>, Rejected<crate::io::OwnedBuffer>> {
        self.submit(Kind::Write, file, buffer, offset)
    }

    pub(crate) fn submit_storage(
        &self,
        file: File,
        buffer: Storage,
        offset: u64,
        write: bool,
    ) -> Result<Operation<Storage>, Rejected<Storage>> {
        self.submit(
            if write { Kind::Write } else { Kind::Read },
            file,
            buffer,
            offset,
        )
    }
    fn submit<B: Pack>(
        &self,
        kind: Kind,
        file: File,
        buffer: B,
        offset: u64,
    ) -> Result<Operation<B>, Rejected<B>> {
        let buffer = buffer.pack();
        if !supported(offset, buffer.len()) {
            return Err(Rejected {
                error: io::ErrorKind::InvalidInput.into(),
                file,
                buffer: B::unpack(buffer),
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
                buffer: B::unpack(buffer),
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
                buffer: B::unpack(buffer),
            }
        })?;
        self.wake.signal();
        Ok(Operation {
            gate,
            response: rx,
            marker: std::marker::PhantomData,
        })
    }
}

/// Inspect a failed batch even after the worker exits. The monitor never
/// retains the ring, a request, or a descriptor.
#[derive(Clone, Default)]
pub struct Recovery(Arc<Report>);

#[derive(Default)]
struct Report {
    #[cfg(test)]
    hide_first_drain: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    delayed_data: std::sync::Mutex<Option<(u64, i32)>>,
    status: std::sync::Mutex<Progress>,
    exit: std::sync::Mutex<OwnerState>,
    // Allocate the retirement event only for pending observers.
    retired: std::sync::OnceLock<crate::primitives::Event>,
}

#[derive(Default)]
struct Progress {
    // Physical positions include holes; report only flights present at failure.
    sparse: Option<(usize, usize)>,
    charge: Option<Box<budget::Charge>>,
    exited: bool,
    details: Option<RecoveryDetails>,
    drainer: Option<thread::ThreadId>,
}

#[derive(Default)]
struct OwnerState {
    result: Option<Result<(), io::ErrorKind>>,
    waiters: Option<crate::primitives::Event>,
}

struct ExitGuard {
    recovery: Recovery,
    result: Result<(), io::ErrorKind>,
}
impl Drop for ExitGuard {
    fn drop(&mut self) {
        let waiters = {
            let mut state = self
                .recovery
                .0
                .exit
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !thread::panicking() {
                let mut progress = self
                    .recovery
                    .0
                    .status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                progress.exited = true;
                progress.settle();
            }
            let OwnerState { result, waiters } = &mut *state;
            exit_signal(result, waiters, self.result)
        };
        if let Some(event) = waiters {
            event.notify_guarded();
        }
    }
}

/// Last observed recovery boundary. Counts describe only the frozen
/// batch. Completed storage may still be held by the caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RecoveryStatus {
    /// Initial batch size, or occupied slots at failure after a refill.
    pub batch: usize,
    /// Requests in that set taken by the kernel, not an array boundary.
    pub consumed: usize,
    /// Requests whose storage the driver still has to retain.
    pub unresolved: usize,
    /// Whether synchronous cleanup left work for later recovery.
    pub deferred: bool,
    /// Whether the first drain marker is submitted and awaiting completion.
    pub drain_armed: bool,
    /// Payloads retired by a successful drain without a matching data CQE.
    /// A delayed CQE cannot be distinguished from a lost one.
    pub retired_by_drain: usize,
}

/// Which thread accepted the disconnected prefix.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryOwner {
    /// The newly spawned thread accepted the work.
    Reaper,
    /// The original owner retained the work after thread creation failed.
    SpawnFailed(io::ErrorKind),
    /// The original owner recovered the work from an unavailable receiver.
    HandoffFailed,
}

/// One coherent observation. None of these counters authorizes reclamation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RecoveryDetails {
    /// The counts of the same observation.
    pub status: RecoveryStatus,
    /// Number of occupied slots when the failed batch was frozen.
    /// Includes any unsubmitted tail.
    pub initially_live: usize,
    /// Occupied submitted slots at disconnection, before thread selection.
    pub quarantined: usize,
    /// None before thread selection or when synchronous cleanup sufficed.
    pub owner: Option<RecoveryOwner>,
    /// Completed periodic reaper scans, saturating at u64::MAX.
    pub scans: u64,
    /// A backup drain was queued. This does not imply its consumption.
    pub backup_queued: bool,
}

/// Mutually exclusive retirement witnesses for one frozen batch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Retirement {
    /// Requests the kernel never took.
    pub unsubmitted: usize,
    /// Includes data completions observed before the failure.
    pub completed_by_cqe: usize,
    /// Requests released by a drain marker without their own completion. Their
    /// outcome is unknown.
    pub retired_by_drain: usize,
}

impl RecoveryStatus {
    /// Return the final classification only after ownership has settled.
    pub fn retirement(&self) -> Option<Retirement> {
        let (unsubmitted, completed_by_cqe, retired_by_drain) = partition(
            self.batch,
            self.consumed,
            self.unresolved,
            self.retired_by_drain,
        )?;
        Some(Retirement {
            unsubmitted,
            completed_by_cqe,
            retired_by_drain,
        })
    }
}

impl Recovery {
    /// None until recovery starts. A zero unresolved count means the
    /// driver has no outstanding payloads in the failed batch.
    pub fn snapshot(&self) -> Option<RecoveryStatus> {
        self.details().map(|entry| entry.status)
    }

    /// Inspect recovery progress without retaining any payload.
    pub fn details(&self) -> Option<RecoveryDetails> {
        self.0.status.lock().unwrap().details
    }

    /// Wait for retirement of an already observed failed batch. Returns
    /// None if recovery has not started. A missing completion without a
    /// safe drain may wait forever. Dropping this wait leaves recovery intact.
    /// Never block the owner or reaper inside a callback on this monitor.
    /// [Driver::drain] checks for those self-waits.
    pub async fn wait_for_retirement(&self) -> Option<RecoveryStatus> {
        let current = self.snapshot()?;
        if current.unresolved == 0 {
            return Some(current);
        }
        let event = self.0.retired.get_or_init(crate::primitives::Event::new);
        // Enroll before checking again. The terminal writer publishes
        // status before looking up the lazily created event.
        let listener = event.listen();
        let checked = self.snapshot()?;
        if let Some(wait) = pending_report(checked.unresolved, listener) {
            wait.await;
            self.snapshot()
        } else {
            Some(checked)
        }
    }

    fn report(&self, status: RecoveryStatus) {
        self.observe(status, None);
    }

    fn observe(&self, mut status: RecoveryStatus, scan: Option<bool>) {
        {
            let mut slot = self.0.status.lock().unwrap();
            if let Some((batch, consumed)) = slot.sparse {
                status.batch = batch;
                status.consumed = consumed;
            }
            let entry = slot.details.get_or_insert(RecoveryDetails {
                status,
                initially_live: status.unresolved,
                quarantined: if status.deferred {
                    status.unresolved
                } else {
                    0
                },
                owner: None,
                scans: 0,
                backup_queued: false,
            });
            if status.deferred && !entry.status.deferred {
                entry.quarantined = status.unresolved;
            }
            (entry.scans, entry.backup_queued) = next_scan(entry.scans, entry.backup_queued, scan);
            entry.status = status;
            slot.settle();
        }
        if status.unresolved == 0 {
            if let Some(event) = self.0.retired.get() {
                event.notify_guarded();
            }
        }
    }
}

/// Allocation policy for the owner's user-space staging buffers.
/// Neither policy changes the ring depth or admission bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Staging {
    /// Reserve both arrays at startup for predictable burst handling.
    #[default]
    Eager,
    /// Allocate on first use and retain capacity between batches.
    OnDemand,
}

/// One ring, with a bounded number of queued and running requests.
pub struct Driver {
    handle: Handle,
    recovery: Recovery,
    worker: Option<thread::JoinHandle<io::Result<()>>>,
}

impl Driver {
    /// Start a dedicated ring owner. Accepts 1 to 256 outstanding operations.
    ///
    /// # Errors
    /// The setup error of the system on a restricted host, and `Unsupported` if
    /// the kernel lacks an operation. The driver needs Linux 5.6.
    pub fn new(capacity: usize) -> io::Result<Self> {
        Self::with_staging(capacity, None, Staging::Eager)
    }

    /// Fail the ring if a batch makes no completion progress for this interval.
    /// Requires Linux extended enter arguments. Does not cancel a syscall on
    /// demand, authorize early buffer reuse or guarantee bounded shutdown.
    pub fn with_stall_timeout(capacity: usize, timeout: std::time::Duration) -> io::Result<Self> {
        Self::with_staging(capacity, Some(timeout), Staging::Eager)
    }

    /// Select the allocation policy and optionally set a stall timeout.
    /// A timeout has the same requirements as [Self::with_stall_timeout].
    pub fn with_staging(
        capacity: usize,
        timeout: Option<std::time::Duration>,
        staging: Staging,
    ) -> io::Result<Self> {
        Self::start(capacity, timeout, staging, operations::probe)
    }

    /// `check` decides whether the ring can do what the driver needs.
    pub(crate) fn start(
        capacity: usize,
        timeout: Option<std::time::Duration>,
        staging: Staging,
        check: fn(&io_uring::IoUring) -> io::Result<()>,
    ) -> io::Result<Self> {
        let stall_ns = match timeout {
            Some(duration) => {
                let nanos =
                    u64::try_from(duration.as_nanos()).map_err(|_| io::ErrorKind::InvalidInput)?;
                if nanos == 0 || nanos > i64::MAX as u64 {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                Some(nanos)
            }
            None => None,
        };
        let reserve = match staging {
            Staging::Eager => capacity,
            Staging::OnDemand => 0,
        };
        if !budget::valid_depth(capacity) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (mut handle, rx) = Handle::pair(capacity);
        if capacity > 1 {
            use rustix::event::{eventfd, EventfdFlags};
            Arc::get_mut(&mut handle.wake).unwrap().fd =
                Some(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
        }
        let wake = handle.wake.clone();
        let recovery = Recovery::default();
        let reporter = recovery.clone();
        let (started, ready) = crate::channel::bounded(1);
        let worker = thread::Builder::new()
            .name("ritsu-uring".into())
            .spawn(move || {
                let depth = capacity.max(8).next_power_of_two() as u32;
                let ring = io_uring::IoUring::new(depth)?;
                check(&ring)?;
                if stall_ns.is_some() && !ring.params().is_feature_ext_arg() {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                if started.try_send(()).is_err() {
                    return Ok(());
                }
                let mut exit = ExitGuard {
                    recovery: reporter.clone(),
                    result: Err(io::ErrorKind::Other),
                };
                let result = owner::drive(ring, rx, reporter, stall_ns, reserve, capacity, wake);
                exit.result = result.as_ref().map(|_| ()).map_err(io::Error::kind);
                result
            })?;
        if ready.recv_blocking().is_err() {
            worker
                .join()
                .map_err(|_| io::Error::other("io_uring setup panicked"))??;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(Self {
            handle,
            recovery,
            worker: Some(worker),
        })
    }

    /// Create a monitor that remains usable after the driver is gone.
    pub fn recovery(&self) -> Recovery {
        self.recovery.clone()
    }

    /// Create another submission endpoint. It does not keep the driver open.
    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }

    /// Close admission for all handles and wait asynchronously for the
    /// owner loop and any reported recovery to finish. The error preserves
    /// the owner's error kind. Use [Self::shutdown] to join the thread and
    /// retrieve the original error. A panic reports Other.
    ///
    /// Wrap this in [crate::time::timeout] to bound the caller's wait.
    /// Cancelling a polled drain keeps admission closed and the owner
    /// running. It neither reclaims storage nor prevents another wait.
    /// A missing terminal witness can leave the wait pending indefinitely.
    /// Polls on the owner or on its unresolved reaper return WouldBlock.
    pub async fn drain(&self) -> io::Result<()> {
        crate::blocking::guarded_drain(
            || {
                let me = thread::current().id();
                let owner = self.worker.as_ref().is_some_and(|w| w.thread().id() == me);
                let progress = self.recovery.0.status.lock().unwrap();
                self_wait(
                    owner,
                    progress.drainer == Some(me),
                    progress.details.map_or(0, |d| d.status.unresolved),
                )
            },
            self.drain_inner(),
        )
        .await
    }

    async fn drain_inner(&self) -> io::Result<()> {
        self.handle.tx.close();
        self.handle.wake.signal();
        let exit = &self.recovery.0.exit;
        let result = loop {
            let listener = {
                let mut state = exit.lock().unwrap();
                if let Some(result) = state.result {
                    break result;
                }
                state
                    .waiters
                    .get_or_insert_with(crate::primitives::Event::new)
                    .listen()
            };
            listener.await;
        };
        self.recovery.wait_for_retirement().await;
        result.map_err(io::Error::from)
    }

    /// Close admission, drain accepted operations and join the worker.
    /// Call from outside the ring thread. Drop closes without joining.
    pub fn shutdown(mut self) -> io::Result<()> {
        self.handle.tx.close();
        self.handle.wake.signal();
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
        self.handle.wake.signal();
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
        assert!(request.prepare(0).is_none());
        let done = ex.run_until(operation).unwrap();
        assert_eq!(done.result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(done.buffer, [123]);
        let retry = handle.read_at(rejected.file, rejected.buffer, 0).unwrap();
        drop(retry);
        assert!(inbox.try_recv().unwrap().prepare(0).is_none());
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
        let request = inbox.try_recv().unwrap();
        assert!(request.reply.start());
        assert_eq!(handle.permits.available_permits(), 0);
        // Simulate the ring task vanishing during a pending operation.
        drop(request);
        assert_eq!(handle.permits.available_permits(), 1);
        drop(inbox);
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

#[cfg(test)]
mod monitor_tests {
    #[test]
    fn migrated_drain_refuses_a_live_reaper_and_preserves_exit() {
        let (handle, _rx) = Handle::pair(1);
        let recovery = Recovery::default();
        let driver = Driver {
            handle,
            recovery: recovery.clone(),
            worker: None,
        };
        let mut cx = Context::from_waker(Waker::noop());
        let mut wait = std::pin::pin!(driver.drain());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        let pending = RecoveryStatus {
            batch: 1,
            consumed: 1,
            unresolved: 1,
            deferred: true,
            drain_armed: true,
            retired_by_drain: 0,
        };
        recovery.report(pending);
        recovery.0.status.lock().unwrap().drainer = Some(thread::current().id());
        assert!(matches!(wait.as_mut().poll(&mut cx),
            Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::WouldBlock));
        assert_eq!(recovery.snapshot(), Some(pending));
        drop(ExitGuard {
            recovery: recovery.clone(),
            result: Ok(()),
        });
        recovery.report(RecoveryStatus {
            unresolved: 0,
            retired_by_drain: 1,
            ..pending
        });
        assert!(matches!(
            std::pin::pin!(driver.drain()).poll(&mut cx),
            Poll::Ready(Ok(()))
        ));
    }

    #[test]
    fn drain_cancellation_preserves_both_exit_and_retirement() {
        let (handle, _rx) = Handle::pair(1);
        let recovery = Recovery::default();
        let driver = Driver {
            handle,
            recovery: recovery.clone(),
            worker: None,
        };
        let exit = ExitGuard {
            recovery: recovery.clone(),
            result: Err(io::ErrorKind::TimedOut),
        };
        let mut cx = Context::from_waker(Waker::noop());
        assert!(!driver.handle.tx.is_closed());
        {
            let mut abandoned = std::pin::pin!(driver.drain());
            assert!(abandoned.as_mut().poll(&mut cx).is_pending());
        }
        assert!(driver.handle.tx.is_closed());
        let mut wait = std::pin::pin!(driver.drain());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        let initial = RecoveryStatus {
            batch: 2,
            consumed: 1,
            unresolved: 1,
            deferred: true,
            drain_armed: false,
            retired_by_drain: 0,
        };
        recovery.report(initial);
        drop(exit);
        assert!(recovery.0.exit.lock().unwrap().waiters.is_none());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        {
            let mut other = std::pin::pin!(driver.drain());
            assert!(other.as_mut().poll(&mut cx).is_pending());
        }
        recovery.observe(
            RecoveryStatus {
                unresolved: 0,
                ..initial
            },
            Some(false),
        );
        for result in [
            wait.as_mut().poll(&mut cx),
            std::pin::pin!(driver.drain()).poll(&mut cx),
        ] {
            assert!(matches!(result,Poll::Ready(Err(e)) if e.kind()==io::ErrorKind::TimedOut));
        }
    }

    use super::*;
    use std::task::Waker;
    #[test]
    fn retirement_reentry_sees_final_status_even_after_a_panicking_peer() {
        use std::sync::mpsc;
        type Observation = (bool, Poll<Option<RecoveryStatus>>);
        struct Reenter(Recovery, mpsc::Sender<Observation>, bool);
        impl std::task::Wake for Reenter {
            fn wake(self: Arc<Self>) {
                let mut cx = Context::from_waker(Waker::noop());
                let observed = std::pin::pin!(self.0.wait_for_retirement()).poll(&mut cx);
                self.1.send((self.2, observed)).unwrap();
                if self.2 {
                    panic!("first observer failed");
                }
            }
        }

        let monitor = Recovery::default();
        let initial = RecoveryStatus {
            batch: 1,
            consumed: 1,
            unresolved: 1,
            deferred: true,
            drain_armed: true,
            retired_by_drain: 0,
        };
        monitor.report(initial);
        let (tx, rx) = mpsc::channel();
        let mut first = std::pin::pin!(monitor.wait_for_retirement());
        let mut second = std::pin::pin!(monitor.wait_for_retirement());
        for (wait, fault) in [(first.as_mut(), true), (second.as_mut(), false)] {
            let probe = Reenter(monitor.clone(), tx.clone(), fault);
            let waker = Waker::from(Arc::new(probe));
            assert!(wait.poll(&mut Context::from_waker(&waker)).is_pending());
        }
        let done = RecoveryStatus {
            unresolved: 0,
            retired_by_drain: 1,
            ..initial
        };
        monitor.report(done);
        for fail in [true, false] {
            assert_eq!(rx.try_recv().unwrap(), (fail, Poll::Ready(Some(done))));
        }
        assert!(rx.try_recv().is_err());
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(first.as_mut().poll(&mut cx), Poll::Ready(Some(done)));
        assert_eq!(second.as_mut().poll(&mut cx), Poll::Ready(Some(done)));
    }

    #[test]
    fn retirement_batch_preserves_live_callbacks_across_partial_scans() {
        use std::sync::mpsc;

        struct Observer(usize, mpsc::Sender<usize>);
        impl std::task::Wake for Observer {
            fn wake(self: Arc<Self>) {
                self.1.send(self.0).unwrap();
                if self.0.is_multiple_of(5) {
                    panic!("isolated retirement callback");
                }
            }
        }

        let monitor = Recovery::default();
        let mut status = RecoveryStatus {
            batch: 4,
            consumed: 4,
            unresolved: 4,
            deferred: true,
            drain_armed: true,
            retired_by_drain: 0,
        };
        monitor.report(status);
        let (tx, rx) = mpsc::channel();
        let mut waits = Vec::new();
        let mut expected = Vec::new();
        for id in 0..32 {
            let mut wait = Box::pin(monitor.wait_for_retirement());
            for key in [id + 32, id] {
                let waker = Waker::from(Arc::new(Observer(key, tx.clone())));
                let mut cx = Context::from_waker(&waker);
                assert!(wait.as_mut().poll(&mut cx).is_pending());
            }
            if id % 3 != 1 {
                waits.push(wait);
                expected.push(id);
            }
        }
        for left in (1..4).rev() {
            status.unresolved = left;
            status.retired_by_drain = 4 - left;
            monitor.observe(status, Some(false));
            assert!(rx.try_recv().is_err());
        }
        status.unresolved = 0;
        status.retired_by_drain = 4;
        monitor.observe(status, Some(false));
        monitor.report(status);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), expected);
        let mut cx = Context::from_waker(Waker::noop());
        for mut wait in waits {
            assert_eq!(wait.as_mut().poll(&mut cx), Poll::Ready(Some(status)));
        }
    }

    #[test]
    fn cancelling_a_detached_peer_cannot_retract_its_wake() {
        use std::sync::{mpsc, Mutex};

        struct Pause(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>);
        impl std::task::Wake for Pause {
            fn wake(self: Arc<Self>) {
                self.0.send(()).unwrap();
                self.1.lock().unwrap().recv().unwrap();
                panic!("contained failure after peer cancellation");
            }
        }
        struct Count(mpsc::Sender<()>);
        impl std::task::Wake for Count {
            fn wake(self: Arc<Self>) {
                self.0.send(()).unwrap();
            }
        }

        let monitor = Recovery::default();
        let mut status = RecoveryStatus {
            batch: 1,
            consumed: 1,
            unresolved: 1,
            deferred: true,
            drain_armed: true,
            retired_by_drain: 0,
        };
        monitor.report(status);
        let (entered, paused) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let (send, received) = mpsc::channel();
        let first = Waker::from(Arc::new(Pause(entered, Mutex::new(gate))));
        let second = Waker::from(Arc::new(Count(send)));
        let mut live = std::pin::pin!(monitor.wait_for_retirement());
        let mut peer = Box::pin(monitor.wait_for_retirement());
        assert!(live
            .as_mut()
            .poll(&mut Context::from_waker(&first))
            .is_pending());
        assert!(peer
            .as_mut()
            .poll(&mut Context::from_waker(&second))
            .is_pending());
        drop(first);
        drop(second);
        status.unresolved = 0;
        status.retired_by_drain = 1;
        std::thread::scope(|scope| {
            scope.spawn(|| monitor.report(status));
            paused.recv().unwrap();
            drop(peer);
            monitor.report(status);
            assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
            resume.send(()).unwrap();
        });
        assert_eq!(received.try_iter().count(), 1);
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(live.as_mut().poll(&mut cx), Poll::Ready(Some(status)));
    }

    #[test]
    fn guarded_iteration_matches_ticket_selection_with_holes() {
        use std::sync::Mutex;

        struct Mark(usize, Arc<Mutex<Vec<usize>>>);
        impl std::task::Wake for Mark {
            fn wake(self: Arc<Self>) {
                self.1.lock().unwrap().push(self.0);
            }
        }
        // Four states per ticket: dropped, unpolled, registered, replaced.
        // Append a listener after cancellation to exercise head reuse.
        for mask in 0..256usize {
            if cfg!(miri) && !matches!(mask, 0 | 1 | 27 | 108 | 177 | 228 | 255) {
                continue;
            }
            let event = crate::primitives::Event::new();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let mut expected = Vec::new();
            let mut listeners: Vec<_> = (0..4).map(|_| Some(Box::pin(event.listen()))).collect();
            for (index, slot) in listeners.iter_mut().enumerate() {
                let state = (mask >> (2 * index)) & 3;
                if state == 0 {
                    *slot = None;
                } else if state >= 2 {
                    for generation in 2..=state {
                        let key = index * 4 + generation;
                        let waker = Waker::from(Arc::new(Mark(key, seen.clone())));
                        let mut cx = Context::from_waker(&waker);
                        assert!(slot.as_mut().unwrap().as_mut().poll(&mut cx).is_pending());
                    }
                    expected.push(index * 4 + state);
                }
            }
            let mut last = std::pin::pin!(event.listen());
            let waker = Waker::from(Arc::new(Mark(16, seen.clone())));
            let mut cx = Context::from_waker(&waker);
            assert!(last.as_mut().poll(&mut cx).is_pending());
            expected.push(16);
            let count = listeners.iter().flatten().count() + 1;
            assert_eq!(event.notify_guarded(), count);
            assert_eq!(event.notify_guarded(), 0);
            assert_eq!(*seen.lock().unwrap(), expected);
            for mut listener in listeners.into_iter().flatten() {
                assert!(listener.as_mut().poll(&mut cx).is_ready());
            }
            assert!(last.as_mut().poll(&mut cx).is_ready());
        }
    }

    #[test]
    fn retirement_waits_do_not_keep_abandoned_listeners() {
        let monitor = Recovery::default();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(std::pin::pin!(monitor.wait_for_retirement())
            .poll(&mut cx)
            .is_ready());
        assert!(monitor.0.retired.get().is_none());
        let initial = RecoveryStatus {
            batch: 2,
            consumed: 2,
            unresolved: 2,
            deferred: true,
            drain_armed: false,
            retired_by_drain: 0,
        };
        assert_eq!(initial.retirement(), None);
        monitor.report(initial);
        let mut wait = std::pin::pin!(monitor.wait_for_retirement());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        {
            let mut abandoned = std::pin::pin!(monitor.wait_for_retirement());
            assert!(abandoned.as_mut().poll(&mut cx).is_pending());
        }
        monitor.observe(
            RecoveryStatus {
                unresolved: 1,
                ..initial
            },
            Some(true),
        );
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        let done = RecoveryStatus {
            unresolved: 0,
            drain_armed: true,
            ..initial
        };
        monitor.observe(done, Some(false));
        assert_eq!(
            monitor.details(),
            Some(RecoveryDetails {
                status: done,
                initially_live: 2,
                quarantined: 2,
                owner: None,
                scans: 2,
                backup_queued: true,
            })
        );
        assert_eq!(next_scan(u64::MAX, false, Some(true)), (u64::MAX, true));
        assert_eq!(wait.as_mut().poll(&mut cx), Poll::Ready(Some(done)));
        assert_eq!(
            std::pin::pin!(monitor.wait_for_retirement()).poll(&mut cx),
            Poll::Ready(Some(done))
        );
    }
}
