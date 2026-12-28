// Every successful retain CAS linearizes one checked increment. Only the
// old value returned by the release RMW decides ownership of the box.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_some() <==> 0 < previous < usize::MAX,
        out.is_some() ==> out.unwrap() == previous + 1,
))]
fn retained(previous: usize) -> Option<usize> {
    if previous == 0 || previous == usize::MAX {
        None
    } else {
        Some(previous + 1)
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == (previous == 1)))]
fn owns_allocation(previous: usize) -> bool {
    previous == 1
}

// Preserve the distinction between a checked-count rejection and
// a failed CAS. Only the failed CAS supplies a new retry count.
macro_rules! retain_attempt {
    ($previous:expr, $next:ident, $cas:expr) => {
        match retained($previous) {
            None => None,
            Some($next) => Some($cas),
        }
    };
}
