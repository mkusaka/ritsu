use super::Runtime;
use crate::io::IoDriver;
use std::{io, thread};

const DEFAULT_CAPACITY: usize = 1024;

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
    pub(super) name: String,
    pub(super) io: IoDriver,
}

impl Default for RuntimeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeBuilder {
    /// Start with available parallelism (at most 64) and 1,024 places per worker.
    pub fn new() -> Self {
        Self {
            workers: thread::available_parallelism()
                .map_or(1, usize::from)
                .min(64),
            capacity: DEFAULT_CAPACITY,
            stealing: false,
            name: "ritsu".into(),
            io: IoDriver::default(),
        }
    }

    /// Number of worker threads, from 1 to 64.
    pub fn workers(mut self, count: usize) -> Self {
        self.workers = count;
        self
    }

    /// The shared limit is this positive number times the worker count. A task
    /// counts from submission until its future is destroyed. Storage
    /// grows with the number of tasks, not with this limit.
    pub fn capacity(mut self, per_worker: usize) -> Self {
        self.capacity = per_worker;
        self
    }

    /// Compatibility option. Workers can always take runnable tasks.
    pub fn work_stealing(mut self, enabled: bool) -> Self {
        self.stealing = enabled;
        self
    }

    /// Prefix for worker thread names. Worker 0 of the default is "ritsu-0".
    pub fn thread_name(mut self, prefix: impl Into<String>) -> Self {
        self.name = prefix.into();
        self
    }

    /// Compatibility option. Both values use the same event queue.
    pub fn io_driver(mut self, driver: IoDriver) -> Self {
        self.io = driver;
        self
    }

    /// Start the workers.
    ///
    /// # Errors
    /// Returns InvalidInput for an invalid worker count, zero or overflowing capacity, or a name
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
