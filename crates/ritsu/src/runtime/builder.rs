use super::Runtime;
use crate::io::IoDriver;
use std::{io, thread};

const DEFAULT_CAPACITY: usize = 1024;
const DEFAULT_EMBEDDED: usize = 2048;

/// Experimental worker implementations, selected with
/// [`RuntimeBuilder::experimental_backend`].
///
/// They accept the same operations and differ in allocation, queueing and
/// steal order. One of them may become the only backend. Variants can change
/// or disappear without notice.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExperimentalBackend {
    /// The default. A mutex inbox and a [`LocalExecutor`](crate::LocalExecutor)
    /// on each worker, with separate allocations for a task and its result.
    #[default]
    Mutex,
    /// The mutex inbox in front of lock-free ticket queues. Task slots are
    /// allocated in blocks when first needed.
    #[cfg(target_has_atomic = "64")]
    Ticket,
    /// Ticket workers with one allocation for the future, its control state
    /// and its result. A join or abort handle can retain that allocation
    /// after the future is destroyed.
    #[cfg(target_has_atomic = "64")]
    Inline,
    /// Inline tasks with bounded atomic admission lanes. A worker takes the
    /// oldest job of a lane and rotates across lanes, so there is no order
    /// across lanes. Attempted steals briefly count toward capacity.
    #[cfg(target_has_atomic = "64")]
    Atomic,
    /// As `Atomic`, with a sequentially consistent transfer cell per seat.
    #[cfg(target_has_atomic = "64")]
    AtomicSlots,
    /// As `AtomicSlots`, with the wake route inside the task allocation for
    /// tasks up to [`RuntimeBuilder::max_embedded_size`]. An escaped waker
    /// then retains the whole allocation.
    #[cfg(target_has_atomic = "64")]
    Embedded,
}

/// Configures and starts a [`Runtime`].
///
/// ```
/// use ritsu::Runtime;
///
/// let runtime = Runtime::builder()
///     .workers(2)
///     .capacity(64)
///     .work_stealing(true)
///     .thread_name("app")
///     .build()
///     .unwrap();
/// let sum = runtime.block_on(async {
///     let task = runtime.spawn_wait(async { 40 }).await.unwrap();
///     task.await.unwrap() + 2
/// });
/// assert_eq!(sum, 42);
/// ```
#[derive(Debug, Clone)]
#[must_use = "a builder does nothing until build is called"]
pub struct RuntimeBuilder {
    pub(super) workers: usize,
    pub(super) capacity: usize,
    pub(super) stealing: bool,
    pub(super) embedded: usize,
    pub(super) name: String,
    pub(super) backend: ExperimentalBackend,
    pub(super) io: IoDriver,
}

impl Default for RuntimeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeBuilder {
    /// Start from the defaults: one worker per unit of
    /// [`available_parallelism`](thread::available_parallelism), 1024
    /// outstanding tasks per worker, no work stealing and workers that wait
    /// for their own sockets.
    pub fn new() -> Self {
        Self {
            workers: thread::available_parallelism().map_or(1, usize::from),
            capacity: DEFAULT_CAPACITY,
            stealing: false,
            embedded: DEFAULT_EMBEDDED,
            name: "ritsu".into(),
            backend: ExperimentalBackend::default(),
            io: IoDriver::default(),
        }
    }

    /// Number of worker threads. Must be positive.
    pub fn workers(mut self, count: usize) -> Self {
        self.workers = count;
        self
    }

    /// Limit on outstanding tasks for each worker. Must be positive. A task
    /// counts from submission until its future is destroyed. Storage
    /// grows with the number of tasks, not with this limit.
    pub fn capacity(mut self, per_worker: usize) -> Self {
        self.capacity = per_worker;
        self
    }

    /// Let idle workers take tasks that have not started. A started task
    /// never moves, and [`Spawner::spawn_on`](super::Spawner::spawn_on)
    /// always pins. Off by default.
    pub fn work_stealing(mut self, enabled: bool) -> Self {
        self.stealing = enabled;
        self
    }

    /// Largest task, in bytes, whose wake route shares its allocation. The
    /// size covers the future, its result and control state. Larger tasks
    /// use a separate signal, and zero disables sharing.
    ///
    /// Only [`ExperimentalBackend::Embedded`] uses this. The default of 2048
    /// is provisional and does not come from a measurement.
    pub fn max_embedded_size(mut self, bytes: usize) -> Self {
        self.embedded = bytes;
        self
    }

    /// Prefix for worker thread names. Worker 0 of the default is "ritsu-0".
    pub fn thread_name(mut self, prefix: impl Into<String>) -> Self {
        self.name = prefix.into();
        self
    }

    /// Select an experimental worker implementation. Not covered by any
    /// compatibility promise.
    pub fn experimental_backend(mut self, backend: ExperimentalBackend) -> Self {
        self.backend = backend;
        self
    }

    /// Choose which thread waits for sockets. With [`IoDriver::Worker`] each
    /// worker does while it is idle, and so does the thread that calls
    /// [`Runtime::block_on`]. This is the default and works with every
    /// backend. [`IoDriver::ReactorThread`] selects one thread for the whole
    /// process instead.
    ///
    /// Workers that cannot set this up use the reactor thread without an
    /// error. See [`Runtime::polling_workers`].
    pub fn io_driver(mut self, driver: IoDriver) -> Self {
        self.io = driver;
        self
    }

    /// Start the workers.
    ///
    /// # Errors
    /// Returns InvalidInput for zero workers, zero capacity or a thread name
    /// containing a NUL byte. Returns the operating system's error if a
    /// thread cannot start, after stopping those already running.
    pub fn build(self) -> io::Result<Runtime> {
        let problem = if self.workers == 0 || self.capacity == 0 {
            "zero workers or capacity"
        } else if self.name.contains('\0') {
            "thread name contains a NUL byte"
        } else {
            return Runtime::start(self);
        };
        Err(io::Error::new(io::ErrorKind::InvalidInput, problem))
    }
}
