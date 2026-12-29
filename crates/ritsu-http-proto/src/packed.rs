//! Storage shared by header and trailer fields.
#[cfg(verus_only)]
use vstd::prelude::*;

/// Entry size, name length and value length, each a u32.
#[cfg_attr(verus_only, verus_verify)]
pub(super) const PREFIX: usize = 12;

/// Estimate only from bytes still available to this head. An incomplete
/// head grows later. Count one extra prefix for the open line.
#[cfg_attr(verus_only, verus_spec(size =>
    requires used <= cap,
    ensures size <= cap - used + 12 * (max_fields + 1),
        size <= input.len() + 12 * (max_fields + 1), size <= isize::MAX,
))]
pub(super) fn head_size(input: &[u8], max_fields: usize, used: usize, cap: usize) -> usize {
    let budget = cap - used;
    let end = if input.len() < budget {
        input.len()
    } else {
        budget
    };
    let mut start = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant start <= end <= input.len(),
        decreases end - start,
    ))]
    while start < end && input[start] != b'\n' {
        start += 1;
    }
    let mut at = start;
    let mut fields = 0;
    let mut size = PREFIX;
    #[cfg_attr(verus_only, verus_spec(
        invariant at <= end <= input.len(), fields <= max_fields,
            size <= at + 12 * (fields + 1),
        decreases end - at,
    ))]
    while at < end && fields < max_fields {
        at += 1;
        let first = at;
        #[cfg_attr(verus_only, verus_spec(
            invariant first <= at <= end <= input.len(),
            decreases end - at,
        ))]
        while at < end && input[at] != b'\n' {
            at += 1;
        }
        if at - first == 1 && input[first] == b'\r' {
            break;
        }
        size = size.saturating_add(PREFIX).saturating_add(at - first);
        fields += 1;
    }
    let estimate = if start > size { start } else { size };
    if estimate > isize::MAX as usize {
        isize::MAX as usize
    } else {
        estimate
    }
}
