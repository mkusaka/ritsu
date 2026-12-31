//! Bounded header and mask checks with no negotiated extensions or open message.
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
#[kani::unwind(16)]
fn websocket_head() {
    // All bytes of either extended length, including nonminimal and
    // high-bit lengths. Both legal mask directions and every two-piece cut.
    let mut raw: [u8; 14] = kani::any();
    let long: bool = kani::any();
    let masked: bool = kani::any();
    let role = if masked { Role::Server } else { Role::Client };
    let at = if long { 10 } else { 4 };
    let len = if long {
        u64::from_be_bytes(raw[2..10].try_into().unwrap())
    } else {
        u64::from(u16::from_be_bytes([raw[2], raw[3]]))
    };
    raw[0] = 0x82;
    raw[1] = (if long { 127 } else { 126 }) | if masked { 0x80 } else { 0 };
    let cut = kani::any_where(|n: &usize| *n <= raw.len());
    let expected = if len > i64::MAX as u64 {
        Err(ProtocolError::LengthOverflow)
    } else if len < (if long { 65536 } else { 126 }) {
        Err(ProtocolError::NonMinimalLength)
    } else {
        let key = masked.then(|| raw[at..at + 4].try_into().unwrap());
        Ok((
            at + if masked { 4 } else { 0 },
            Some((true, Opcode::Binary, len as usize, key)),
        ))
    };
    assert_eq!(
        head_at(&raw, cut, role),
        expected,
        "WebSocket extended header length"
    );
}

#[kani::proof]
#[kani::unwind(9)]
fn websocket_frame() {
    // One binary octet from either side. Compare the encoded wire with the
    // production header reader at every cut and unmask just the payload.
    let masked: bool = kani::any();
    let (sender, receiver, key) = if masked {
        (Role::Client, Role::Server, Some(kani::any()))
    } else {
        (Role::Server, Role::Client, None)
    };
    let body: [u8; 1] = kani::any();
    let mut wire = Vec::with_capacity(7);
    Encoder::new(sender)
        .encode(true, Opcode::Binary, &body, key, &mut wire)
        .unwrap();
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let (used, head) = head_at(&wire, cut, receiver).unwrap();
    assert_eq!(
        head,
        Some((true, Opcode::Binary, 1, key)),
        "WebSocket binary round trip"
    );
    if let Some(key) = key {
        apply_mask(key, 0, &mut wire[used..]);
    }
    assert_eq!(&wire[used..], &body);
}

// Two complete blocks exercise the iterator boundary and its write order,
// with arbitrary payload, key and existing prefix.
fn mask_blocks<const N: usize>() {
    let data: [u8; N] = kani::any();
    let key: [u8; 4] = kani::any();
    let prefix: u8 = kani::any();
    let mut appended = Vec::with_capacity(N + 1);
    appended.push(prefix);
    extend_masked(&mut appended, key, &data);
    assert_eq!(appended.len(), data.len() + 1);
    assert_eq!(appended[0], prefix);
    let i = kani::any_where(|i: &usize| *i < data.len());
    assert_eq!(
        appended[i + 1],
        data[i] ^ key[i % 4],
        "WebSocket mask block order"
    );
}

#[kani::proof]
#[kani::unwind(34)]
fn websocket_mask_blocks() {
    mask_blocks::<32>();
}

#[kani::proof]
#[kani::unwind(130)]
fn websocket_mask_wide_blocks() {
    mask_blocks::<128>();
}

#[kani::proof]
#[kani::unwind(10)]
fn websocket_mask() {
    // Every cut within eight payload octets, with arbitrary key and
    // offsets including wrapping modulo four at usize::MAX.
    let data: [u8; 8] = kani::any();
    let key: [u8; 4] = kani::any();
    let offset: usize = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= data.len());
    let mut split = data;
    apply_mask(key, offset, &mut split[..cut]);
    apply_mask(key, offset.wrapping_add(cut), &mut split[cut..]);
    let mut whole = data;
    apply_mask(key, offset, &mut whole);
    assert_eq!(split, whole, "WebSocket mask split");
    let i = kani::any_where(|i: &usize| *i < data.len());
    assert_eq!(
        whole[i],
        data[i] ^ key[(offset % 4 + i) % 4],
        "WebSocket mask phase"
    );
    apply_mask(key, offset, &mut whole);
    assert_eq!(whole, data, "WebSocket mask involution");
}
