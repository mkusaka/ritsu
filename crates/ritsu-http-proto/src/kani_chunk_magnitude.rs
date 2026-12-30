use super::{chunk_size, ParseError};

fn hex(byte: u8) -> Option<u64> {
    Some(u64::from(match byte {
        b'0'..=b'9' => byte - b'0',
        b'A'..=b'F' => byte - b'A' + 10,
        b'a'..=b'f' => byte - b'a' + 10,
        _ => return None,
    }))
}

#[kani::proof]
#[kani::unwind(6)]
fn http1_chunk_short_size() {
    // All size strings through two octets, too short to hold a valid extension.
    let [a, b]: [u8; 2] = kani::any();
    let raw = [a, b];
    let len = kani::any_where(|n: &usize| *n <= raw.len());
    let expected = match len {
        0 => None,
        1 => hex(a),
        _ => hex(a).zip(hex(b)).map(|(hi, lo)| hi * 16 + lo),
    };
    assert_eq!(
        chunk_size(&raw[..len]).ok(),
        expected.map(|n| (n, 0)),
        "HTTP/1 short hexadecimal size"
    );
}

#[kani::proof]
#[kani::unwind(19)]
fn http1_chunk_magnitude() {
    // The 16-digit maximum followed by any further hexadecimal digit.
    let mut upper = *b"ffffffffffffffff0";
    upper[16] = b"0123456789abcdef"[(kani::any::<u8>() & 0x0f) as usize];
    assert_eq!(
        chunk_size(&upper[..16]),
        Ok((u64::MAX, 0)),
        "HTTP/1 chunk magnitude"
    );
    assert_eq!(chunk_size(&upper), Err(ParseError::InvalidChunkSize));
}
