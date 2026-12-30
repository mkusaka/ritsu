//! Bounded, sequential checks on the production codecs; no transport or allocation failures.
use crate::{
    body::chunk_size,
    encode_chunk, encode_last_chunk, encode_request,
    h3::{frame, qpack, varint},
    BodyEvent, BodyLength, ChunkedDecoder, Framing, Headers, Limits, Method, RequestHead,
    RequestParser,
};

fn request_at(wire: &[u8], cut: usize) -> Result<(usize, Option<RequestHead>), crate::ParseError> {
    let mut parser = RequestParser::new(Limits::default());
    let (used, head) = parser.parse(&wire[..cut])?;
    if head.is_some() {
        return Ok((used, head));
    }
    assert_eq!(used, cut);
    let (rest, head) = parser.parse(&wire[cut..])?;
    Ok((used + rest, head))
}

#[kani::proof]
#[kani::unwind(44)]
fn http1_head() {
    // Symbolic text at the request target, both legal and malformed, with a
    // complete start line, Host and terminator. Every cut includes the suffix.
    let octet: u8 = kani::any();
    let mut raw = *b"GET /x HTTP/1.1\r\nHost: a\r\n\r\n!";
    raw[5] = octet;
    let cut = kani::any_where(|n: &usize| *n <= raw.len());
    assert_eq!(
        request_at(&raw, cut),
        request_at(&raw, raw.len()),
        "HTTP/1 split head"
    );

    let path = [b'/', b'a' + (octet % 26)];
    let path = std::str::from_utf8(&path).unwrap();
    let mut headers = Headers::new();
    headers.append("host", b"a").unwrap();
    let mut wire = Vec::new();
    let length = 1 + u64::from(octet);
    encode_request(
        &mut wire,
        &Method::Get,
        path,
        &headers,
        BodyLength::Fixed(length),
        None,
    )
    .unwrap();
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let (used, head) = request_at(&wire, cut).unwrap();
    let head = head.unwrap();
    assert!(
        used == wire.len()
            && head.target == path
            && head.method == Method::Get
            && head.framing == Framing::Length(length),
        "HTTP/1 request round trip"
    );
}

fn chunks_at(wire: &[u8], cut: usize) -> Result<(Vec<u8>, usize, bool), crate::ParseError> {
    let mut decoder = ChunkedDecoder::new(Limits::default());
    let mut data = Vec::with_capacity(wire.len());
    let mut total = 0;
    for mut piece in [&wire[..cut], &wire[cut..]] {
        loop {
            let (used, event) = decoder.decode(piece, 2)?;
            total += used;
            piece = &piece[used..];
            match event {
                BodyEvent::Data(payload) => {
                    assert!(!payload.is_empty() && used > 0);
                    data.extend_from_slice(payload);
                }
                BodyEvent::End => return Ok((data, total, true)),
                BodyEvent::NeedInput => {
                    assert!(piece.is_empty());
                    break;
                }
            }
        }
    }
    Ok((data, total, false))
}

#[kani::proof]
#[kani::unwind(22)]
fn http1_chunks() {
    // Symbolic chunk line up to 17 bytes (long enough to overflow u64), and
    // a complete body with 0–2 data bytes plus one pipelined suffix byte.
    let line: [u8; 17] = kani::any();
    let len = kani::any_where(|n: &usize| *n <= line.len());
    if let Ok((size, ext)) = chunk_size(&line[..len]) {
        let digits = std::str::from_utf8(&line[..len - ext]).unwrap();
        assert_eq!(
            u64::from_str_radix(digits, 16),
            Ok(size),
            "HTTP/1 chunk magnitude"
        );
    }
    let data: [u8; 2] = kani::any();
    let size = kani::any_where(|n: &usize| *n <= data.len());
    let mut wire = Vec::new();
    encode_chunk(&mut wire, &data[..size]);
    encode_last_chunk(&mut wire, &Headers::new()).unwrap();
    let end = wire.len();
    wire.push(b'!');
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let (decoded, used, done) = chunks_at(&wire, cut).unwrap();
    assert!(
        done && used == end && decoded == data[..size],
        "HTTP/1 chunk split round trip"
    );
}

#[kani::proof]
#[kani::unwind(20)]
fn quic_varint() {
    // Any u64 (including unencodable values), any wire width and any cut.
    let value: u64 = kani::any();
    let mut wire = Vec::with_capacity(8);
    assert_eq!(varint::encode(&mut wire, value), value <= varint::MAX);
    if value <= varint::MAX {
        assert_eq!(
            varint::decode(&wire),
            Some((value, &[][..])),
            "QUIC integer round trip"
        );
    } else {
        assert!(wire.is_empty());
    }
    let bytes: [u8; 8] = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= bytes.len());
    let (decoded, rest) = varint::decode(&bytes).unwrap();
    let size = 1 << (bytes[0] >> 6);
    assert_eq!(rest, &bytes[size..], "QUIC integer wire width");
    assert_eq!(
        varint::decode(&bytes[..cut]),
        (cut >= size).then(|| (decoded, &bytes[size..cut]))
    );
}

#[kani::proof]
#[kani::unwind(22)]
fn h3_header() {
    // Arbitrary header octets (including two eight-byte integers), and
    // one opaque frame with any extension type and two payload octets.
    let raw: [u8; 16] = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= raw.len());
    let all = frame::decode(&raw);
    match frame::decode(&raw[..cut]) {
        Err(e) => assert!(all == Err(e)),
        Ok(Some((head, rest))) => {
            assert!(all == Ok(Some((head, &raw[cut - rest.len()..]))));
        }
        Ok(None) => (),
    }
    let kind = kani::any_where(|n: &u64| *n >= 64 && *n <= varint::MAX);
    let body: [u8; 2] = kani::any();
    let wire = frame::encode(kind, &body).unwrap();
    let cut = kani::any_where(|n: &usize| *n < wire.len());
    // The stateless API keeps the prefix rather than parsing the suffix alone.
    assert!(frame::decode(&wire[..cut]) == Ok(None));
    let (head, rest) = frame::decode(&wire).unwrap().unwrap();
    assert!(
        head.kind == kind && head.payload == body && rest.is_empty(),
        "HTTP/3 frame round trip"
    );
}

#[kani::proof]
#[kani::unwind(112)]
fn qpack_section_and_stream() {
    // A single indexed static field (including invalid indices) and a
    // complete static round trip. No dynamic inserts are negotiated.
    let field_byte = 0xc0 | (kani::any::<u8>() & 0x3f);
    let block = qpack::Block::Head;
    let parsed = qpack::decode(block, &[0, 0, field_byte]);
    if field_byte < 255 {
        let fields = parsed.unwrap();
        let wire = qpack::encode(block, &fields).unwrap();
        assert_eq!(
            qpack::decode(block, &wire),
            Ok(fields),
            "QPACK indexed round trip"
        );
    } else {
        assert!(parsed.is_err());
    }
    // Ten arbitrary bytes reach the last continuation shift. Compare the
    // retained instruction state as well as the result for every cut.
    let data: [u8; 10] = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= data.len());
    let mut whole = qpack::Instructions::decoder();
    let mut split = whole;
    let expected = whole.feed(&data);
    let _ = split.feed(&data[..cut]);
    let result = split.feed(&data[cut..]);
    assert!(
        result == expected && split == whole,
        "QPACK instruction split"
    );
    assert!(
        qpack::Instructions::decoder().feed(&[0x7f, 0]).is_ok(),
        "QPACK cancellation continuation"
    );
}
