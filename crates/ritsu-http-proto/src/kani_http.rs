//! Bounded, sequential checks on the production codecs; no transport or allocation failures.
use crate::{
    body::chunk_size,
    encode_chunk, encode_request, encode_response,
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
#[kani::unwind(31)]
fn http1_head() {
    // A symbolic target in a bodyless GET with one Host field. Every cut
    // must return the original target and leave a one-byte wire suffix.
    let path = if kani::any::<bool>() { "/a" } else { "/b" };
    let mut headers = Headers::new();
    headers.append("host", b"a").unwrap();
    let mut wire = Vec::new();
    encode_request(
        &mut wire,
        &Method::Get,
        path,
        &headers,
        BodyLength::None,
        None,
    )
    .unwrap();
    let end = wire.len();
    wire.push(b'!');
    let cut = kani::any_where(|n: &usize| *n <= wire.len());
    let (used, head) = request_at(&wire, cut).unwrap();
    let head = head.unwrap();
    assert!(
        used == end
            && head.target == path
            && head.method == Method::Get
            && head.framing == Framing::Length(0),
        "HTTP/1 request round trip"
    );
}

#[kani::proof]
#[kani::unwind(32)]
fn http1_response_head() {
    // Two symbolic 2xx status codes with differently sized reason phrases,
    // no fields, and an unread suffix. The expected head is known at each cut.
    let status = Status::new(if kani::any::<bool>() { 200 } else { 204 }).unwrap();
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
    assert_eq!(n, end);
    assert_eq!(
        parsed.unwrap().status,
        status,
        "HTTP/1 response status round trip"
    );
}

#[kani::proof]
#[kani::unwind(19)]
fn http1_chunk_magnitude() {
    // Any two wire octets, and the 16-digit maximum followed by any further
    // hexadecimal digit. Extensions are not generated past two bytes.
    let line: [u8; 2] = kani::any();
    let len = kani::any_where(|n: &usize| *n <= line.len());
    if let Ok((size, ext)) = chunk_size(&line[..len]) {
        let digits = std::str::from_utf8(&line[..len - ext]).unwrap();
        assert_eq!(u64::from_str_radix(digits, 16), Ok(size));
    }
    let mut upper = *b"ffffffffffffffff0";
    upper[16] = b"0123456789abcdef"[(kani::any::<u8>() & 0x0f) as usize];
    assert_eq!(
        chunk_size(&upper[..16]),
        Ok((u64::MAX, 0)),
        "HTTP/1 chunk magnitude"
    );
    assert_eq!(chunk_size(&upper), Err(crate::ParseError::InvalidChunkSize));
}

#[kani::proof]
#[kani::unwind(9)]
fn http1_chunks() {
    // One 1–2 byte chunk, split at any position in the size line. The data
    // consumes only the announced octets and leaves its CRLF untouched.
    let data: [u8; 2] = kani::any();
    let size = 1 + usize::from(kani::any::<bool>());
    let mut wire = Vec::new();
    encode_chunk(&mut wire, &data[..size]);
    assert_eq!(wire.len(), 3 + size + 2, "HTTP/1 chunk split round trip");
    let (line, rest) = wire.split_at(3);
    let cut = kani::any_where(|n: &usize| *n <= line.len());
    let mut decoder = ChunkedDecoder::new(Limits::default());
    assert_eq!(
        decoder.decode(&line[..cut], 2),
        Ok((cut, BodyEvent::NeedInput))
    );
    assert_eq!(
        decoder.decode(&line[cut..], 2),
        Ok((line.len() - cut, BodyEvent::NeedInput))
    );
    assert_eq!(
        decoder.decode(rest, 2),
        Ok((size, BodyEvent::Data(&data[..size]))),
        "HTTP/1 chunk split round trip"
    );
    assert_eq!(&rest[size..], b"\r\n");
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
