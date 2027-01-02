use super::chunk_size;
use crate::framing::{line_byte, LineStep};
use alloc::vec::Vec;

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
#[kani::unwind(7)]
fn http1_chunks() {
    // One symbolic payload byte. Each size-line prefix has an exact
    // scanner state, including the CR/LF split.
    let byte: u8 = kani::any();
    let raw = [b'1', b'\r', b'\n', byte, b'\r', b'\n'];
    let mut wire = Vec::with_capacity(raw.len());
    crate::encode_chunk(&mut wire, &[byte]);
    assert_eq!(wire.as_slice(), &raw, "HTTP/1 chunk split round trip");

    let cut = kani::any_where(|n: &u8| *n < 3);
    let mut digits = Vec::with_capacity(1);
    if cut != 0 {
        digits.push(b'1');
    }
    let mut cr = cut == 2;
    let expected = if cr {
        LineStep::Complete
    } else {
        LineStep::More
    };
    assert_eq!(
        line_byte(&mut digits, &mut cr, raw[cut as usize], 1),
        expected
    );
    assert_eq!(cr, cut == 1);
    assert_eq!(chunk_size(&digits), Ok((1, 0)));
}
