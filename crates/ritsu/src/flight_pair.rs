//! Keep the descriptor and the non-Copy loan paired through the entire
//! kernel-visible interval. Only terminal or unsubmitted flights thaw.
use std::mem::ManuallyDrop;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(out => ensures out@ == (file, buffer)))]
pub(crate) fn hold_pair<F, B>(file: F, buffer: B) -> ManuallyDrop<(F, B)> {
    ManuallyDrop::new((file, buffer))
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == data@))]
pub(crate) fn thaw_pair<F, B>(data: ManuallyDrop<(F, B)>) -> (F, B) {
    ManuallyDrop::into_inner(data)
}

// A single-shot CQE has either a byte count or a negated errno.
// Preserve the saturating conversion even for malformed i32::MIN.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        rc >= 0 ==> out.is_ok() && out.unwrap() == rc,
        rc < 0 ==> out.is_err() && out.unwrap_err() > 0
            && out.unwrap_err() == (if rc == i32::MIN { i32::MAX as int } else { -(rc as int) }),
))]
pub(crate) fn decode_result(rc: i32) -> Result<usize, i32> {
    if rc >= 0 {
        Ok(rc as usize)
    } else if rc == i32::MIN {
        Err(i32::MAX)
    } else {
        Err(-rc)
    }
}
