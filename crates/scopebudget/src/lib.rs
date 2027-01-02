//! Unpublished test budgets over explicitly selected work. `scopebudget` is a
//! working name. The instrumented code paths are observations, not static bounds.
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(feature = "copy")]
pub mod copy;
pub mod heap;
pub mod process;
pub mod stack;

/// What to do with a non-passing observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Allow,
    Warn,
    Deny,
}

/// The observation, independently of its reporting level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Over,
    Inconclusive,
    NotFound,
}

/// The name and reporting level of one assertion. The selected backend owns
/// any measurement state; naming an assertion never starts a collector.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    name: &'a str,
    level: Level,
}

impl<'a> Scope<'a> {
    pub const fn new(name: &'a str, level: Level) -> Self {
        Self { name, level }
    }

    #[track_caller]
    fn report(self, verdict: Verdict, detail: impl FnOnce(&mut String)) -> Verdict {
        if verdict != Verdict::Pass && self.level != Level::Allow {
            let mut message = format!("budget {}: {verdict:?}", self.name);
            detail(&mut message);
            assert!(self.level != Level::Deny, "{message}");
            eprintln!("{message}");
        }
        verdict
    }

    #[track_caller]
    fn measure(self, verdict: Verdict, metrics: &[Metric]) -> Verdict {
        self.report(verdict, |out| {
            use std::fmt::Write;
            for metric in metrics {
                let _ = write!(out, "\n{metric}");
            }
        })
    }
}

struct Metric(&'static str, usize, usize);

impl Metric {
    fn verdict(&self) -> Verdict {
        if self.1 > self.2 {
            Verdict::Over
        } else {
            Verdict::Pass
        }
    }
}

impl std::fmt::Display for Metric {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}: observed {}, limit {}", self.0, self.1, self.2)
    }
}

#[doc(hidden)]
#[track_caller]
pub fn future_size<F: std::future::Future>(
    scope: Scope<'_>,
    limit: usize,
    future: F,
) -> (F, Verdict) {
    let metric = Metric("future bytes", size_of::<F>(), limit);
    (future, scope.measure(metric.verdict(), &[metric]))
}

#[doc(hidden)]
#[track_caller]
pub fn wakes<T>(
    scope: Scope<'_>,
    counter: &std::sync::atomic::AtomicUsize,
    limit: usize,
    work: impl FnOnce() -> T,
) -> (T, Verdict) {
    use std::sync::atomic::Ordering::Relaxed;
    let before = counter.load(Relaxed);
    let value = work();
    let verdict = match counter.load(Relaxed).checked_sub(before) {
        Some(n) => {
            let metric = Metric("observer wakes", n, limit);
            scope.measure(metric.verdict(), &[metric])
        }
        None => scope.measure(Verdict::Inconclusive, &[]),
    };
    (value, verdict)
}

/// Check the scoped allocator's calls and byte budgets. Install `heap::Allocator`
/// in this test executable, not in the library under test.
/// ```
/// use scopebudget::{assert_heap, heap::{Allocator, Limits}, Level, Scope, Verdict};
/// #[global_allocator]
/// static ALLOCATOR: Allocator = Allocator;
/// let (answer, verdict) = assert_heap!(Scope::new("ready", Level::Deny), Limits::NO_ALLOC, { 42 });
/// assert_eq!((answer, verdict), (42, Verdict::Pass));
/// ```
#[macro_export]
macro_rules! assert_heap {
    ($scope:expr, $limits:expr, $work:block) => {
        $crate::heap::check($scope, $limits, || $work)
    };
}

/// Measure a stack watermark, not stack reserved by the compiler. Without the
/// `stack` feature or a supported native target the verdict is inconclusive.
/// ```
/// use scopebudget::{assert_stack, Level, Scope, Verdict};
/// let (answer, verdict) = assert_stack!(Scope::new("small call", Level::Allow), 4096, { 42 });
/// assert_eq!(answer, 42);
/// assert_ne!(verdict, Verdict::NotFound);
/// ```
#[macro_export]
macro_rules! assert_stack {
    ($scope:expr, $limit:expr, $work:block) => {
        $crate::stack::check($scope, $limit, || $work)
    };
}

/// Check a future's layout without polling it or claiming a stack bound.
/// ```
/// use scopebudget::{assert_future_size, Level, Scope, Verdict};
/// let (_future, verdict) = assert_future_size!(Scope::new("ready", Level::Deny), 32, async { 42 });
/// assert_eq!(verdict, Verdict::Pass);
/// ```
#[macro_export]
macro_rules! assert_future_size {
    ($scope:expr, $limit:expr, $future:expr) => {
        $crate::future_size($scope, $limit, $future)
    };
}

/// Check synchronous deliveries to an explicit observer, not scheduler wakes.
/// ```
/// use scopebudget::{assert_wakes, Level, Scope, Verdict};
/// use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
/// let observer = AtomicUsize::new(0);
/// let (_, verdict) = assert_wakes!(Scope::new("one observer", Level::Deny), &observer, 1, {
///     observer.fetch_add(1, Relaxed);
/// });
/// assert_eq!(verdict, Verdict::Pass);
/// ```
#[macro_export]
macro_rules! assert_wakes {
    ($scope:expr, $counter:expr, $limit:expr, $work:block) => {
        $crate::wakes($scope, $counter, $limit, || $work)
    };
}
