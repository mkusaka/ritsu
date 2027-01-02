//! Structural checks shared by header and trailer lines, before token validation.
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum FieldError {
    Fold,
    MissingColon,
    Space,
    Limit,
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        (out == Err(FieldError::Fold)) == (line.len() > 0 && (line@[0] == 32 || line@[0] == 9)),
        match out {
            Err(FieldError::Fold) => true,
            Err(FieldError::MissingColon) => forall|j: int| 0 <= j < line.len() ==> #[trigger] line@[j] != 58,
            _ => exists|i: int| 0 <= i < line.len() && #[trigger] line@[i] == 58
                && (forall|j: int| 0 <= j < i ==> #[trigger] line@[j] != 58)
                && out == (if i > 0 && (line@[i-1] == 32 || line@[i-1] == 9) { Err(FieldError::Space) }
                    else if fields >= limit { Err(FieldError::Limit) } else { Ok(i as usize) }),
        },
        match out { Ok(k) => k < line.len() && fields < limit, _ => true },
))]
pub(super) fn field_colon(line: &[u8], fields: usize, limit: usize) -> Result<usize, FieldError> {
    if !line.is_empty() && matches!(line[0], b' ' | b'\t') {
        return Err(FieldError::Fold);
    }
    let mut i = 0usize;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            i <= line.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] line@[j] != 58,
        decreases line.len() - i,
    ))]
    while i < line.len() && line[i] != b':' {
        i += 1;
    }
    if i == line.len() {
        return Err(FieldError::MissingColon);
    }
    if i > 0 && matches!(line[i - 1], b' ' | b'\t') {
        return Err(FieldError::Space);
    }
    if fields >= limit {
        return Err(FieldError::Limit);
    }
    Ok(i)
}

#[cfg(any(feature = "alloc", verus_only))]
#[cfg_attr(verus_only, verus_spec(
    ensures final(out)@ == old(out)@ + name@ + seq![58u8, 32u8] + value@ + seq![13u8, 10u8],
))]
pub(super) fn write_field(out: &mut Vec<u8>, name: &[u8], value: &[u8]) {
    out.extend_from_slice(name);
    // Explicit bytes expose the separator and CRLF to the round-trip proof.
    out.extend_from_slice(&[58u8, 32]);
    out.extend_from_slice(value);
    out.extend_from_slice(&[13u8, 10]);
}
