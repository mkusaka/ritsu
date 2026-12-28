/// How [`Driver::new`] selects its backend.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Try native setup once. Fall back only on known unavailable setup.
    Auto,
    /// Require a working Linux ring.
    Native,
    /// Use a bounded set of blocking workers.
    Blocking,
    /// Defer file operations until the owner explicitly steps them.
    Manual,
}

#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
pub(crate) enum Dispatch {
    Cancelled,
    Empty,
    Read,
    Write,
}

#[cfg_attr(verus_only, verus_spec(out => ensures out <==> policy == Policy::Auto && unavailable))]
fn fallback(policy: Policy, unavailable: bool) -> bool {
    match policy {
        Policy::Auto => unavailable,
        _ => false,
    }
}

// The proof root supplies `action`, the same decision as a specification.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == action(started, length, write),
        (out == Dispatch::Cancelled) <==> !started,
        (out == Dispatch::Empty) <==> started && length == 0,
        (out == Dispatch::Read) <==> started && length > 0 && !write,
        (out == Dispatch::Write) <==> started && length > 0 && write,
))]
pub(crate) fn dispatch(started: bool, length: usize, write: bool) -> Dispatch {
    if !started {
        Dispatch::Cancelled
    } else if length == 0 {
        Dispatch::Empty
    } else if write {
        Dispatch::Write
    } else {
        Dispatch::Read
    }
}
