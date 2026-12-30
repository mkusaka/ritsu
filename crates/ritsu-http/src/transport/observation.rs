use std::task::Poll;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Complete poll_fn even when the inner future would wait.
#[cfg_attr(verus_only, verus_spec(out => ensures
    out == Poll::Ready(match poll { Poll::Pending => None, Poll::Ready(v) => Some(v) }),
))]
pub(super) fn once<T>(poll: Poll<T>) -> Poll<Option<T>> {
    Poll::Ready(match poll {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    })
}
