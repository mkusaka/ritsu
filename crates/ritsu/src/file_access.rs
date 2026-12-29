//! A blocking syscall owns the loan until it returns. There is deliberately
//! no second cancellation check between start and completion.
use super::Transfer;
#[cfg(verus_only)]
use vstd::prelude::*;

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires match transfer {
        Transfer::Cancelled(_) => interrupted.requires(()),
        Transfer::Empty(_) => true,
        Transfer::Read(b,n) => read.requires((context,b,n)),
        Transfer::Write(b) => write.requires((context,b)),
    },
    ensures match transfer {
        Transfer::Cancelled(b) => out.0 == b && out.1.is_err() && interrupted.ensures((),out.1.unwrap_err()),
        Transfer::Empty(b) => out == (b,Ok::<usize,E>(0)),
        Transfer::Read(b,n) => read.ensures((context,b,n),out),
        Transfer::Write(b) => write.ensures((context,b),out),
    },
))]
pub(super) fn access<C, B, E>(
    transfer: Transfer<B>,
    context: C,
    interrupted: impl FnOnce() -> E,
    read: impl FnOnce(C, B, usize) -> (B, Result<usize, E>),
    write: impl FnOnce(C, B) -> (B, Result<usize, E>),
) -> (B, Result<usize, E>) {
    match transfer {
        Transfer::Cancelled(buffer) => (buffer, Err(interrupted())),
        Transfer::Empty(buffer) => (buffer, Ok(0)),
        Transfer::Read(buffer, len) => read(context, buffer, len),
        Transfer::Write(buffer) => write(context, buffer),
    }
}
