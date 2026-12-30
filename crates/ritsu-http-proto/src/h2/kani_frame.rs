//! One frame after a valid empty SETTINGS, no transport or stream state.
use super::*;

#[kani::proof]
#[kani::unwind(32)]
fn h2_header() {
    let raw: [u8; HEADER] = kani::any();
    let limit: usize = kani::any();
    let len = u32::from_be_bytes([0, raw[0], raw[1], raw[2]]) as usize;
    match read_header(&raw, limit) {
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

    // One DATA frame with one symbolic payload byte and every two-piece cut.
    let stream = kani::any_where(|id: &u32| *id > 0 && *id < 1 << 31);
    let body: [u8; 1] = kani::any();
    let flags = u8::from(kani::any::<bool>());
    let mut tx = Codec::new();
    assert!(tx.advance(tx.pending().len()));
    tx.append(0, flags, stream, &body).unwrap();
    let wire = tx.pending();
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let mut rx = Codec::new();
    assert!(matches!(rx.receive(PREFACE), (24, Ok(None))));
    assert!(matches!(
        rx.receive(&[0, 0, 0, 4, 0, 0, 0, 0, 0]),
        (9, Ok(Some(_)))
    ));
    let (used, result) = rx.receive(&wire[..cut]);
    assert_eq!(used, cut);
    let frame = if let Some(frame) = result.unwrap() {
        assert_eq!(cut, wire.len());
        frame
    } else {
        let (n, result) = rx.receive(&wire[cut..]);
        assert_eq!(used + n, wire.len());
        result.unwrap().unwrap()
    };
    assert!(
        frame.stream == stream && frame.flags == flags && frame.payload == Payload::Data(&body),
        "HTTP/2 split round trip"
    );
}
