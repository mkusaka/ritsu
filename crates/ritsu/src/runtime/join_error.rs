use crate::Cancelled;
use std::{
    any::Any,
    borrow::Cow,
    fmt,
    sync::{Mutex, PoisonError},
};

pub(super) type Payload = Box<dyn Any + Send>;

/// Why a remote task finished without a value.
///
/// Returned by [`RemoteTask`](super::RemoteTask),
/// [`JoinSet`](super::JoinSet) and [`TaskGroup`](super::TaskGroup).
///
/// A panic while polling the future, or in its destructor, is reported as a
/// panic. If both unwind, the error carries the payload of the poll. Every
/// other way to lose the value, including shutdown, is a cancellation.
///
/// The error owns the panic payload. Dropping the error runs the destructor
/// of that payload on the current thread, outside any runtime isolation. The
/// runtime isolates it only when the result was never observed.
///
/// # Equality
/// Two cancellations are equal. A payload cannot be compared, so a panic is
/// not equal to anything, including itself.
///
/// ```
/// let runtime = ritsu::Runtime::new(1, 1).unwrap();
/// let task = runtime.spawn(async { panic!("lost") }).unwrap();
/// let error = ritsu::LocalExecutor::new().run_until(task).unwrap_err();
/// assert!(error.is_panic());
/// let payload = error.into_panic();
/// assert_eq!(payload.downcast_ref::<&str>(), Some(&"lost"));
/// ```
pub struct JoinError(Reason);

// The boxed mutex makes a Send-only payload Sync and keeps the error at the
// size of a pointer. Every join result stores space for one.
enum Reason {
    Cancelled,
    Panic(Box<Mutex<Payload>>),
}

impl JoinError {
    pub(super) fn cancelled() -> Self {
        Self(Reason::Cancelled)
    }

    pub(crate) fn panic(payload: Payload) -> Self {
        Self(Reason::Panic(Box::new(Mutex::new(payload))))
    }

    /// The task was aborted, abandoned or discarded by shutdown.
    pub fn is_cancelled(&self) -> bool {
        matches!(self.0, Reason::Cancelled)
    }

    /// The task panicked.
    pub fn is_panic(&self) -> bool {
        !self.is_cancelled()
    }

    /// Take the panic payload. Pass it to [`std::panic::resume_unwind`] to
    /// continue the panic on this thread.
    ///
    /// # Panics
    /// Panics if the task was cancelled. See [`Self::try_into_panic`].
    pub fn into_panic(self) -> Box<dyn Any + Send> {
        self.try_into_panic()
            .expect("the task was cancelled and has no panic payload")
    }

    /// Take the panic payload, or return the error if the task was cancelled.
    pub fn try_into_panic(self) -> Result<Box<dyn Any + Send>, Self> {
        match self.0 {
            Reason::Panic(payload) => {
                Ok(payload.into_inner().unwrap_or_else(PoisonError::into_inner))
            }
            Reason::Cancelled => Err(self),
        }
    }

    // Only the two payload types produced by the panic macros carry text.
    fn describe<T>(&self, show: impl FnOnce(Option<&str>) -> T) -> Option<T> {
        let Reason::Panic(payload) = &self.0 else {
            return None;
        };
        // Formatting can reenter this error through a user-supplied
        // writer. Snapshot owned text before calling it without the lock.
        let text = {
            let payload = payload.lock().unwrap_or_else(PoisonError::into_inner);
            payload
                .downcast_ref::<&'static str>()
                .copied()
                .map(Cow::Borrowed)
                .or_else(|| payload.downcast_ref::<String>().cloned().map(Cow::Owned))
        };
        Some(show(text.as_deref()))
    }
}

impl From<JoinError> for std::io::Error {
    /// Wrap the join error in an I/O error of kind `Other`. Retrieve it with `get_ref`.
    fn from(error: JoinError) -> Self {
        Self::other(error)
    }
}

impl From<Cancelled> for JoinError {
    fn from(_: Cancelled) -> Self {
        Self::cancelled()
    }
}

impl PartialEq for JoinError {
    fn eq(&self, other: &Self) -> bool {
        self.is_cancelled() && other.is_cancelled()
    }
}

impl fmt::Debug for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.describe(|text| match text {
            Some(text) => write!(f, "JoinError::Panic({text:?})"),
            None => f.write_str("JoinError::Panic(..)"),
        })
        .unwrap_or_else(|| f.write_str("JoinError::Cancelled"))
    }
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.describe(|text| match text {
            Some(text) => write!(f, "task panicked: {text}"),
            None => f.write_str("task panicked"),
        })
        .unwrap_or_else(|| f.write_str("task was cancelled"))
    }
}

impl std::error::Error for JoinError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    struct Inspect<'a> {
        error: &'a JoinError,
    }
    impl Write for Inspect<'_> {
        fn write_str(&mut self, _: &str) -> fmt::Result {
            // A formatter may recursively log this same error. Check the
            // lock directly so that a regression fails instead of hanging.
            let Reason::Panic(payload) = &self.error.0 else {
                unreachable!()
            };
            assert!(
                payload.try_lock().is_ok(),
                "payload locked across formatting"
            );
            Ok(())
        }
    }

    #[test]
    fn formatting_does_not_hold_the_payload_lock() {
        for payload in [
            Box::new("static") as Payload,
            Box::new(String::from("owned")),
            Box::new(13u32),
        ] {
            let error = JoinError::panic(payload);
            write!(Inspect { error: &error }, "{error} {error:?}").unwrap();
        }
    }
}
