//! Choose one cleanup adapter and transfer the item to it exactly once.
#[cfg(verus_only)]
use vstd::prelude::*;

/// During unwinding only the guarded adapter may receive the item.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires if unwinding { guarded.requires((item,)) } else { ordinary.requires((item,)) },
    ensures if unwinding { guarded.ensures((item,), out) } else { ordinary.ensures((item,), out) },
))]
pub(super) fn finish_one<T, R, A: FnOnce(T) -> R, B: FnOnce(T) -> R>(
    item: T,
    unwinding: bool,
    guarded: A,
    ordinary: B,
) -> R {
    if unwinding {
        guarded(item)
    } else {
        ordinary(item)
    }
}
