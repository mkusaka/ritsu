use std::fmt;

/// Why a submission was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnErrorKind {
    /// Every eligible worker is at capacity. A later attempt may succeed.
    Full,
    /// The runtime is shutting down. Later attempts fail as well.
    Closed,
    /// The requested worker index does not exist.
    InvalidWorker,
}

/// A rejected submission, together with the future that was not started.
///
/// The future has never been polled. Take it back with [`Self::into_inner`]
/// to retry or run it elsewhere. Dropping the error drops the future on the
/// current thread.
///
/// ```
/// use ritsu::{runtime::SpawnErrorKind, LocalExecutor, Runtime};
///
/// let runtime = Runtime::new(1, 1).unwrap();
/// let held = runtime.spawn(std::future::pending::<()>()).unwrap();
/// let error = runtime.spawn(async { 42 }).unwrap_err();
/// assert_eq!(error.kind(), SpawnErrorKind::Full);
/// let value = LocalExecutor::new().run_until(error.into_inner());
/// assert_eq!(value, 42);
/// # drop(held);
/// ```
pub struct SpawnError<F> {
    kind: SpawnErrorKind,
    future: F,
}

impl<F> SpawnError<F> {
    pub(super) fn new(kind: SpawnErrorKind, future: F) -> Self {
        Self { kind, future }
    }

    /// The reason for the rejection.
    pub fn kind(&self) -> SpawnErrorKind {
        self.kind
    }

    /// Every eligible worker was at capacity.
    pub fn is_full(&self) -> bool {
        self.kind == SpawnErrorKind::Full
    }

    /// The runtime no longer accepts work.
    pub fn is_closed(&self) -> bool {
        self.kind == SpawnErrorKind::Closed
    }

    /// Take back the future that was not started.
    pub fn into_inner(self) -> F {
        self.future
    }
}

impl<F> fmt::Debug for SpawnError<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpawnError")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl<F> fmt::Display for SpawnError<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.kind {
            SpawnErrorKind::Full => "every eligible worker is at capacity",
            SpawnErrorKind::Closed => "the runtime is shut down",
            SpawnErrorKind::InvalidWorker => "no worker has this index",
        })
    }
}

impl<F> std::error::Error for SpawnError<F> {}
