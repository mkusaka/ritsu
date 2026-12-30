//! One nine-byte frame header and one outbound data octet; no handshake or stream state.
use super::*;

#[kani::proof]
#[kani::unwind(16)]
fn h2_header() {
    let raw: [u8; HEADER] = kani::any();
    let limit: usize = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= HEADER);
    let mut gathered = Vec::with_capacity(HEADER);
    assert_eq!(gather(&mut gathered, &raw[..cut], HEADER), (cut, &[][..]));
    assert_eq!(
        gather(&mut gathered, &raw[cut..], HEADER),
        (HEADER - cut, &[][..])
    );
    assert_eq!(gathered, raw, "HTTP/2 gather every header cut");
    let len = u32::from_be_bytes([0, raw[0], raw[1], raw[2]]) as usize;
    match read_header(&gathered, limit) {
        Ok(h) => {
            assert_eq!(h.len, len, "HTTP/2 length octets");
            assert_eq!(
                h.stream,
                u32::from_be_bytes(raw[5..].try_into().unwrap()) & 0x7fff_ffff,
                "HTTP/2 reserved stream bit"
            );
            assert!(len <= limit && h.ty == raw[3] && h.flags == raw[4]);
        }
        Err(e) => assert!(e == Error::FrameSize && len > limit),
    }

    // A production writer and header reader, with one DATA octet as the unread suffix.
    let stream = kani::any_where(|id: &u32| *id > 0 && *id < 1 << 31);
    let body: [u8; 1] = kani::any();
    let flags = u8::from(kani::any::<bool>());
    let mut tx = Codec::new();
    assert!(tx.advance(tx.pending().len()));
    tx.send(0, flags, stream, &body).unwrap();
    let wire = tx.pending();
    let (head, tail) = wire.split_at(HEADER);
    let head = read_header(head, settings::INITIAL).unwrap();
    assert!(
        head.stream == stream
            && head.flags == flags
            && head.ty == 0
            && head.len == 1
            && tail == body,
        "HTTP/2 frame head round trip"
    );
}
