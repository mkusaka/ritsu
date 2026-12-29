//! Values that follow a future instead of a thread.
//!
//! Declare a key with [task_local!](crate::task_local!) and bind a value
//! with [LocalKey::scope]. The value lives in the scope and is swapped into
//! thread-local storage for each poll. A future can therefore move between
//! threads at any await point. Spawned tasks do not inherit values. Wrap
//! the spawned future in its own scope to pass one on.
//!
//! A task polled inside a scope, by `tick`, `run_until` or `block_on` on the
//! same thread, sees the values of that scope.
use std::{
    cell::RefCell,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

/// Declare task-local keys.
///
/// ```
/// ritsu::task_local! {
///     /// The request served by this task.
///     static REQUEST: u64;
/// }
/// # ritsu::LocalExecutor::new().run_until(async {
/// assert!(REQUEST.try_with(|_| ()).is_err());
/// let seen = REQUEST.scope(7, async { REQUEST.get() }).await;
/// assert_eq!(seen, 7);
/// # });
/// ```
#[macro_export]
macro_rules! task_local {
    ($($(#[$attr:meta])* $vis:vis static $name:ident: $type:ty);+ $(;)?) => {$(
        $(#[$attr])*
        $vis static $name: $crate::task_local::LocalKey<$type> = {
            ::std::thread_local! {
                static SLOT: ::std::cell::RefCell<::std::option::Option<$type>> =
                    const { ::std::cell::RefCell::new(::std::option::Option::None) };
            }
            $crate::task_local::LocalKey::__new(&SLOT)
        };
    )+};
}

type Slot<T> = std::thread::LocalKey<RefCell<Option<T>>>;

/// A task-local key. Create it with [task_local!](crate::task_local!).
pub struct LocalKey<T: 'static> {
    slot: &'static Slot<T>,
}

/// No scope of this key encloses the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessError;
impl std::fmt::Display for AccessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("task-local value is not set")
    }
}
impl std::error::Error for AccessError {}

impl<T: 'static> LocalKey<T> {
    #[doc(hidden)]
    pub const fn __new(slot: &'static Slot<T>) -> Self {
        Self { slot }
    }

    /// Bind a value while the future is polled and while it is dropped.
    ///
    /// An inner scope of the same key hides the outer value until it is
    /// pending or done. The outer value is restored after every poll, also
    /// if the poll panics. The future is dropped inside the scope as soon as
    /// it completes, or when the scope itself is dropped. The value is
    /// dropped after the future, outside the scope. A scope dropped inside a
    /// [with](Self::with) closure of the same key drops its future without
    /// rebinding, so destructors see the value that closure reads.
    ///
    /// # Panics
    /// Polling panics if it happens inside a [with](Self::with) closure of
    /// the same key, since that closure borrows the storage.
    pub fn scope<F: Future>(&'static self, value: T, future: F) -> Scope<T, F> {
        Scope {
            future: Some(future),
            value: Some(value),
            key: self,
        }
    }

    /// Bind a value for a synchronous call.
    ///
    /// # Panics
    /// Panics if called inside a [with](Self::with) closure of the same key.
    pub fn sync_scope<R>(&'static self, value: T, f: impl FnOnce() -> R) -> R {
        let mut value = Some(value);
        let _bound = Bound::enter(self, &mut value).expect(BUSY);
        f()
    }

    /// Read the innermost value.
    ///
    /// # Panics
    /// Panics outside a scope. The closure must not enter a scope of the
    /// same key.
    pub fn with<R>(&'static self, f: impl FnOnce(&T) -> R) -> R {
        self.try_with(f).expect("task-local value is not set")
    }

    /// Read the innermost value, or fail without calling the closure if
    /// there is no scope.
    pub fn try_with<R>(&'static self, f: impl FnOnce(&T) -> R) -> Result<R, AccessError> {
        self.slot
            .try_with(|slot| slot.borrow().as_ref().map(f))
            .ok()
            .flatten()
            .ok_or(AccessError)
    }

    /// Clone the innermost value.
    ///
    /// # Panics
    /// Panics outside a scope.
    pub fn get(&'static self) -> T
    where
        T: Clone,
    {
        self.with(T::clone)
    }
}

const BUSY: &str = "cannot enter a task-local scope while its key is borrowed or destroyed";

/// The value is in thread-local storage. Dropping this swaps it back.
struct Bound<'a, T: 'static> {
    key: &'static LocalKey<T>,
    value: &'a mut Option<T>,
}
impl<'a, T> Bound<'a, T> {
    fn enter(key: &'static LocalKey<T>, value: &'a mut Option<T>) -> Option<Self> {
        let swap = |slot: &RefCell<Option<T>>| {
            let mut slot = slot.try_borrow_mut().ok()?;
            std::mem::swap(&mut *slot, value);
            Some(())
        };
        key.slot.try_with(swap).ok().flatten()?;
        Some(Self { key, value })
    }
}
impl<T> Drop for Bound<'_, T> {
    fn drop(&mut self) {
        // Every borrow made inside the scope ended with its closure.
        let swap = |slot: &RefCell<Option<T>>| std::mem::swap(&mut *slot.borrow_mut(), self.value);
        self.key.slot.with(swap);
    }
}

pin_project_lite::pin_project! {
    /// A future with a bound task-local value. See [LocalKey::scope].
    #[must_use = "futures do nothing unless polled"]
    pub struct Scope<T: 'static, F> {
        #[pin]
        future: Option<F>,
        value: Option<T>,
        key: &'static LocalKey<T>,
    }

    impl<T: 'static, F> PinnedDrop for Scope<T, F> {
        fn drop(this: Pin<&mut Self>) {
            let mut this = this.project();
            if this.future.is_some() {
                // Without storage the future is still dropped, unbound.
                let _bound = Bound::enter(this.key, this.value);
                this.future.set(None);
            }
        }
    }
}

impl<T, F: Future> Future for Scope<T, F> {
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let mut this = self.project();
        let future = this.future.as_mut().as_pin_mut();
        let future = future.expect("task-local scope polled after completion");
        let _bound = Bound::enter(this.key, this.value).expect(BUSY);
        let output = std::task::ready!(future.poll(cx));
        this.future.set(None);
        Poll::Ready(output)
    }
}
