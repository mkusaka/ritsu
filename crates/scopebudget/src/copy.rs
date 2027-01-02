//! Optional budgets for a diagnostic executable with a linked copy hook and
//! an instrumented Arc. Inline copies and uninstrumented refcounts are not observed.
use crate::{Metric, Scope, Verdict};

fn observed(
    scope: Scope<'_>,
    bytes: usize,
    arcs: usize,
    sample: Option<(usize, usize)>,
) -> Verdict {
    let Some((copied, increments)) = sample else {
        return scope.measure(Verdict::Inconclusive, &[]);
    };
    let metrics = [
        Metric("linked copy bytes", copied, bytes),
        Metric("Arc increments", increments, arcs),
    ];
    let verdict = if metrics.iter().any(|m| m.verdict() == Verdict::Over) {
        Verdict::Over
    } else {
        Verdict::Pass
    };
    scope.measure(verdict, &metrics)
}

#[doc(hidden)]
#[track_caller]
pub fn check<T>(
    scope: Scope<'_>,
    bytes: usize,
    arcs: usize,
    work: impl FnOnce() -> T,
) -> (T, Verdict) {
    #[cfg(all(scopebudget_copy_hook, not(miri)))]
    let (value, sample) = native::capture(work);
    #[cfg(not(all(scopebudget_copy_hook, not(miri))))]
    let (value, sample) = (work(), None);
    (value, observed(scope, bytes, arcs, sample))
}

#[cfg(all(scopebudget_copy_hook, not(miri)))]
mod native {
    unsafe extern "C" {
        fn ritsu_copy_guard_begin() -> std::ffi::c_int;
        fn ritsu_copy_guard_end(bytes: *mut usize, increments: *mut usize);
    }

    struct Window;
    impl Drop for Window {
        fn drop(&mut self) {
            read();
        }
    }

    fn read() -> (usize, usize) {
        let (mut bytes, mut increments) = (0, 0);
        // SAFETY: this thread owns the active window in the linked hook; both outputs are writable.
        unsafe { ritsu_copy_guard_end(&mut bytes, &mut increments) };
        (bytes, increments)
    }

    pub(super) fn capture<T>(work: impl FnOnce() -> T) -> (T, Option<(usize, usize)>) {
        // SAFETY: the linked hook starts counters local to this thread and borrows no Rust data.
        if unsafe { ritsu_copy_guard_begin() } == 0 {
            return (work(), None);
        }
        let window = Window;
        let value = work();
        let counts = read();
        std::mem::forget(window);
        (value, Some(counts))
    }
}

/// Check observed copy bytes and Arc increments. Without the linked diagnostic
/// hook (or when a nested window cannot start), the verdict is inconclusive.
/// Enable `copy`; only a native test executable which links the two hook
/// symbols may set `--cfg scopebudget_copy_hook`.
/// ```
/// use scopebudget::{assert_copy_budget, Level, Scope, Verdict};
/// let (answer, verdict) = assert_copy_budget!(Scope::new("literal", Level::Allow), 0, 0, { 42 });
/// assert_eq!(answer, 42);
/// assert!(matches!(verdict, Verdict::Pass | Verdict::Inconclusive));
/// ```
#[macro_export]
macro_rules! assert_copy_budget {
    ($scope:expr, $bytes:expr, $arcs:expr, $work:block) => {
        $crate::copy::check($scope, $bytes, $arcs, || $work)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Level::Allow;

    #[test]
    fn both_limits_are_enforced() {
        let scope = Scope::new("fixture", Allow);
        for (sample, expect) in [
            (Some((32, 0)), Verdict::Pass),
            (Some((33, 0)), Verdict::Over),
            (Some((0, 1)), Verdict::Over),
            (None, Verdict::Inconclusive),
        ] {
            assert_eq!(observed(scope, 32, 0, sample), expect);
        }
    }

    #[cfg(not(all(scopebudget_copy_hook, not(miri))))]
    #[test]
    fn absent_hook_runs_the_work_without_passing() {
        assert_eq!(
            assert_copy_budget!(Scope::new("unlinked", Allow), 0, 0, { 42 }),
            (42, Verdict::Inconclusive)
        );
    }
}
