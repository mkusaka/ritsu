use super::append_digit;

#[kani::proof]
fn http1_chunk_magnitude() {
    // One iteration of the production size scanner, with any prior u64
    // magnitude and any wire octet. Use wider arithmetic for the oracle.
    let total: u64 = kani::any();
    let byte: u8 = kani::any();
    let expected = char::from(byte)
        .to_digit(16)
        .and_then(|digit| u64::try_from(u128::from(total) * 16 + u128::from(digit)).ok());
    assert_eq!(
        append_digit(total, byte, 16),
        expected,
        "HTTP/1 chunk magnitude"
    );
}
