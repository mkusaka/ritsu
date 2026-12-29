//! Differential test of the checked UTF-8 assumptions in proofs/support/std_specs.rs.
//! The independent recognizer follows the byte ranges of RFC 3629 section 4.

fn reference(b: &[u8]) -> Result<(), (usize, bool)> {
    let mut start = 0;
    while start < b.len() {
        let (width, second) = match b[start] {
            0..=0x7f => (1, 0..=0),
            0xc2..=0xdf => (2, 0x80..=0xbf),
            0xe0 => (3, 0xa0..=0xbf),
            0xe1..=0xec | 0xee..=0xef => (3, 0x80..=0xbf),
            0xed => (3, 0x80..=0x9f),
            0xf0 => (4, 0x90..=0xbf),
            0xf1..=0xf3 => (4, 0x80..=0xbf),
            0xf4 => (4, 0x80..=0x8f),
            _ => return Err((start, true)),
        };
        for i in 1..width {
            let Some(byte) = b.get(start + i) else {
                return Err((start, false));
            };
            let range = if i == 1 { second.clone() } else { 0x80..=0xbf };
            if !range.contains(byte) {
                return Err((start, true));
            }
        }
        start += width;
    }
    Ok(())
}

#[test]
fn checked_utf8() {
    // Exercise every four-byte string in release; keep debug CI bounded.
    let max_width = if cfg!(debug_assertions) { 2 } else { 4 };
    for width in 0..=max_width {
        for n in 0..1u64 << (8 * width) {
            let bytes = n.to_le_bytes();
            let b = &bytes[..width];
            let actual = std::str::from_utf8(b)
                .map(|s| assert_eq!(s.as_bytes(), b))
                .map_err(|e| (e.valid_up_to(), e.error_len().is_some()));
            assert_eq!(actual, reference(b), "{b:x?}");
        }
    }
}
