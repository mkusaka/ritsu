use super::chunk_size;
use crate::framing::{scan_line, LineStep};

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
#[kani::unwind(9)]
fn http1_chunks() {
    // One 1–2 byte chunk. Scan its size line at any cut, leaving the data
    // and trailing CRLF unread, then decode the actual announced size.
    let data: [u8; 2] = kani::any();
    let size = 1 + usize::from(kani::any::<bool>());
    let mut wire = Vec::with_capacity(7);
    crate::encode_chunk(&mut wire, &data[..size]);
    assert_eq!(wire.len(), 3 + size + 2, "HTTP/1 chunk split round trip");
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let mut digits = Vec::with_capacity(1);
    let mut cr = false;
    let (used, step) = scan_line(&mut digits, &mut cr, &wire[..cut], 1);
    let end = if step == LineStep::Complete {
        used
    } else {
        assert_eq!((used, step), (cut, LineStep::More));
        let (used, step) = scan_line(&mut digits, &mut cr, &wire[cut..], 1);
        assert_eq!(step, LineStep::Complete);
        cut + used
    };
    assert_eq!(end, 3);
    assert_eq!(
        chunk_size(&digits),
        Ok((size as u64, 0)),
        "HTTP/1 chunk split round trip"
    );
    assert_eq!(&wire[end..end + size], &data[..size]);
    assert_eq!(&wire[end + size..], b"\r\n");
}
