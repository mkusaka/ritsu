//! Bounded, sequential checks on the production codecs; no transport or allocation failures.
use crate::{
    body::chunk_size,
    encode_chunk, encode_last_chunk, encode_request, encode_response,
    h3::{frame, qpack, varint},
    BodyEvent, BodyLength, ChunkedDecoder, Framing, Headers, Limits, Method, RequestHead,
    RequestParser, ResponseParser, Status,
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

#[kani::proof]
#[kani::unwind(40)]
fn http1_response_head() {
    // One of ten symbolic 2xx status codes and its reason phrase, no fields.
    // Compare split input including the unread suffix with contiguous parsing.
    let status = Status::new(200 + u16::from(kani::any::<u8>() % 10)).unwrap();
    let mut wire = Vec::new();
    encode_response(&mut wire, status, &Headers::new(), BodyLength::None, None).unwrap();
    let end = wire.len();
    wire.push(b'!');
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let mut parser = ResponseParser::new(Limits::default());
    let (used, first) = parser.parse(&wire[..cut]).unwrap();
    let (n, parsed) = if first.is_some() {
        (used, first)
    } else {
        assert_eq!(used, cut);
        let (n, rest) = parser.parse(&wire[cut..]).unwrap();
        (used + n, rest)
    };
    assert_eq!(
        (n, &parsed),
        (
            end,
            &ResponseParser::new(Limits::default())
                .parse(&wire)
                .unwrap()
                .1
        )
    );
    assert_eq!(
        parsed.unwrap().status,
        status,
        "HTTP/1 response status round trip"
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
    // A two-byte opaque extension type and any of the four length widths.
    // The standalone varint check covers the other type widths. This cut
    // excludes SETTINGS and identifier payload grammar.
    let mut raw: [u8; 12] = kani::any();
    raw[0] = 0x40;
    raw[1] |= 0x40;
    let cut = kani::any_where(|n: &usize| *n <= raw.len());
    let all = frame::decode(&raw);
    match frame::decode(&raw[..cut]) {
        Err(e) => assert!(all == Err(e)),
        Ok(Some((head, rest))) => {
            assert!(all == Ok(Some((head, &raw[cut - rest.len()..]))));
        }
        Ok(None) => (),
    }
    let kind = 64 + u64::from(kani::any::<u8>());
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
#[kani::unwind(18)]
fn qpack_section_and_stream() {
    // An arbitrary Required Insert Count and one of the first two static
    // entries. No dynamic inserts are negotiated. Capping the index keeps
    // this a codec check rather than a search through the entire table.
    let count: u8 = kani::any();
    let field_byte = 0xc0 | u8::from(kani::any::<bool>());
    let block = qpack::Block::Head;
    let parsed = qpack::decode(block, &[count, 0, field_byte]);
    if count == 0 {
        let fields = parsed.unwrap();
        let wire = qpack::encode(block, &fields).unwrap();
        assert_eq!(wire, [0, 0, field_byte], "QPACK indexed round trip");
        assert_eq!(qpack::decode(block, &wire), Ok(fields));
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
