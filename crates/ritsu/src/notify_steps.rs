//! Transfer a notification obligation after releasing the publisher's
//! local right. The lock or waker contains no user payload.
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == owner,
))]
pub(crate) fn after_release<T, O>(_right: T, owner: Option<O>) -> Option<O> {
    owner
}
