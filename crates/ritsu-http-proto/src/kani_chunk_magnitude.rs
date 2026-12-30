use super::{chunk_size, ParseError};

#[kani::proof]
#[kani::unwind(19)]
fn http1_chunk_magnitude() {
    // Any two wire octets, and the 16-digit maximum followed by any further
    // hexadecimal digit. Extensions are not generated past two bytes.
    let line: [u8; 2] = kani::any();
    let len = kani::any_where(|n: &usize| *n <= line.len());
    if let Ok((size, ext)) = chunk_size(&line[..len]) {
        let digits = std::str::from_utf8(&line[..len - ext]).unwrap();
        assert_eq!(u64::from_str_radix(digits, 16), Ok(size));
    }
    let mut upper = *b"ffffffffffffffff0";
    upper[16] = b"0123456789abcdef"[(kani::any::<u8>() & 0x0f) as usize];
    assert_eq!(
        chunk_size(&upper[..16]),
        Ok((u64::MAX, 0)),
        "HTTP/1 chunk magnitude"
    );
    assert_eq!(chunk_size(&upper), Err(ParseError::InvalidChunkSize));
}
