use super::chunk_size;
use crate::framing::{line_byte, LineStep};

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
    // One 1–2 byte chunk. Compare the writer to the wire shape, then check
    // the original byte-step scanner on both fragments of the size line.
    let data: [u8; 2] = kani::any();
    let size = 1 + usize::from(kani::any::<bool>());
    let raw = [b'0' + size as u8, b'\r', b'\n'];
    let mut wire = Vec::with_capacity(7);
    crate::encode_chunk(&mut wire, &data[..size]);
    assert_eq!(
        wire.len(),
        raw.len() + size + 2,
        "HTTP/1 chunk split round trip"
    );
    assert_eq!(&wire[..raw.len()], &raw);
    assert_eq!(&wire[raw.len()..raw.len() + size], &data[..size]);
    assert_eq!(&wire[raw.len() + size..], b"\r\n");

    let cut = kani::any_where(|n: &usize| *n <= raw.len());
    let (mut digits, mut cr, mut used) = (Vec::with_capacity(1), false, 0);
    for piece in [&raw[..cut], &raw[cut..]] {
        for &byte in piece {
            used += 1;
            let expected = if used == raw.len() {
                LineStep::Complete
            } else {
                LineStep::More
            };
            assert_eq!(line_byte(&mut digits, &mut cr, byte, 1), expected);
        }
    }
    assert_eq!(used, raw.len());
    assert_eq!(
        chunk_size(&digits),
        Ok((size as u64, 0)),
        "HTTP/1 chunk split round trip"
    );
}
