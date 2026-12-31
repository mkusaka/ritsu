use super::{check, Error};

#[kani::proof]
fn h3_header_limit() {
    // All single-octet types and all announced u64 lengths, before payload
    // buffering. Larger extension types have the same default length rule.
    let kind = u64::from(kani::any::<u8>());
    let len: u64 = kani::any();
    let allowed = match kind {
        2 | 5 | 6 | 8 | 9 => return assert_eq!(check(kind, len), Err(Error::Unexpected)),
        3 | 7 | 13 => return assert_eq!(check(kind, len).is_ok(), (1..=8).contains(&len)),
        1 => 1 << 16,
        4 => 1 << 10,
        _ => 1 << 20,
    };
    assert_eq!(
        check(kind, len).is_ok(),
        len <= allowed,
        "HTTP/3 payload limit"
    );
}
