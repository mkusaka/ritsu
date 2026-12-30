//! One wire header, up to two round-trip payload bytes, and two masking blocks.
use super::*;

type Head = (bool, Opcode, usize, Option<[u8; 4]>);

fn head_at(raw: &[u8], cut: usize, role: Role) -> Result<(usize, Option<Head>), ProtocolError> {
    let (mut header, mut filled, mut size) = ([0; 14], 0, 0);
    let limits = (usize::MAX, usize::MAX);
    let (n, first) = rules::read_header(
        &raw[..cut],
        &mut header,
        &mut filled,
        role,
        false,
        &mut size,
        limits,
    )?;
    let (n, decoded) = if first.is_some() {
        (n, first)
    } else {
        assert_eq!(n, cut);
        let (m, rest) = rules::read_header(
            &raw[cut..],
            &mut header,
            &mut filled,
            role,
            false,
            &mut size,
            limits,
        )?;
        (n + m, rest)
    };
    Ok((n, decoded.map(|f| (f.fin, f.opcode, f.length, f.key))))
}

#[kani::proof]
#[kani::unwind(18)]
fn websocket_head() {
    let raw: [u8; 14] = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= raw.len());
    let masked: bool = kani::any();
    let (sender, receiver, key) = if masked {
        (Role::Client, Role::Server, Some(kani::any()))
    } else {
        (Role::Server, Role::Client, None)
    };
    let whole = head_at(&raw, raw.len(), receiver);
    assert_eq!(
        whole,
        head_at(&raw, cut, receiver),
        "WebSocket header split"
    );
    if let Ok((_, Some((_, _, _, key)))) = whole {
        assert_eq!(key.is_some(), masked, "WebSocket mask direction");
    }

    let body: [u8; 2] = kani::any();
    let len = kani::any_where(|n: &usize| *n <= body.len());
    let mut wire = Vec::new();
    Encoder::new(sender)
        .encode(true, Opcode::Binary, &body[..len], key, &mut wire)
        .unwrap();
    let mut decoder = Decoder::new(receiver, Limits::default());
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let (n, event) = decoder.decode(&mut wire[..cut]).unwrap();
    assert_eq!(n, cut);
    let event = if event.is_some() {
        assert_eq!(cut, wire.len());
        event
    } else {
        let (m, event) = decoder.decode(&mut wire[cut..]).unwrap();
        assert_eq!(n + m, wire.len());
        event
    };
    assert!(
        matches!(event, Some(Event::Message(Message::Binary(data))) if data == body[..len]),
        "WebSocket binary round trip"
    );
}

#[kani::proof]
#[kani::unwind(36)]
fn websocket_mask() {
    // Two whole blocks exercise the iterator boundary, with a symbolic
    // existing prefix. In-place split checks cover all cut positions and
    // offsets including wrapping modulo four at usize::MAX.
    let data: [u8; 32] = kani::any();
    let key: [u8; 4] = kani::any();
    let prefix: u8 = kani::any();
    let mut appended = vec![prefix];
    extend_masked(&mut appended, key, &data);
    assert_eq!(appended.len(), data.len() + 1);
    assert_eq!(appended[0], prefix);
    for i in 0..data.len() {
        assert_eq!(
            appended[i + 1],
            data[i] ^ key[i % 4],
            "WebSocket mask block order"
        );
    }

    let offset: usize = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= data.len());
    let mut split = data;
    apply_mask(key, offset, &mut split[..cut]);
    apply_mask(key, offset.wrapping_add(cut), &mut split[cut..]);
    let mut whole = data;
    apply_mask(key, offset, &mut whole);
    assert_eq!(split, whole, "WebSocket mask split");
    apply_mask(key, offset, &mut whole);
    assert_eq!(whole, data, "WebSocket mask involution");
}
