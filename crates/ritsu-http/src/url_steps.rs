//! Target validation and path segment stack used by URL normalization.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(ok => ensures
    ok == (forall|i: int| 0 <= i < bytes.len() ==> 33 <= #[trigger] bytes[i] <= 126),
    ok ==> forall|i: int| 0 <= i < bytes.len() ==> {
        let b = #[trigger] bytes[i];
        b != 0 && b != 10 && b != 13 && b != 32
    },
))]
pub(super) fn graphic(bytes: &[u8]) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= bytes.len(),
            forall|j: int| 0 <= j < i ==> 33 <= #[trigger] bytes[j] <= 126,
        decreases bytes.len() - i,
    ))]
    while i < bytes.len() {
        if !bytes[i].is_ascii_graphic() {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_only, verus_spec(ensures
    final(kept)@ == if dots == 0 { old(kept)@.push(segment) } else {
        let prefix = if dots == 2 && old(kept)@.len() > 0 {
            old(kept)@.drop_last()
        } else { old(kept)@ };
        if last { prefix.push("") } else { prefix }
    },
))]
pub(super) fn push_segment<'a>(kept: &mut Vec<&'a str>, segment: &'a str, dots: usize, last: bool) {
    match dots {
        0 => kept.push(segment),
        count => {
            if count == 2 {
                kept.pop();
            }
            if last {
                kept.push("");
            }
        }
    }
}
