use ritsu_http_proto::{
    h2::{
        frame::{Frame, Payload},
        hpack,
        streams::{Action, Streams},
    },
    h3::{
        fields::{Fields, Receiver},
        frame,
        qpack::{self, Block, Field},
        Error,
    },
};

// Use a fresh H2 stream to isolate HTTP validation from its flow-control and
// rate limits. For trailers first open a request with no declared length.
fn h2(list: &[Field], trailers: bool) -> Option<Fields> {
    let mut streams = Streams::new(1);
    let mut send = |bytes: &[u8], end: bool| {
        let frame = Frame {
            stream: 1,
            flags: if end { 5 } else { 4 },
            len: bytes.len(),
            payload: Payload::Headers(bytes),
        };
        let (action, fields) = streams.receive(frame, true).unwrap();
        assert!(matches!(
            action,
            Action::Open(..) | Action::Trailers(_) | Action::Reset(..) | Action::NotImplemented(_)
        ));
        fields
    };
    if trailers {
        // Static GET, https, /, then a literal indexed-name :authority = x.
        assert!(send(b"\x82\x87\x84\x01\x01x", false).is_some());
    }
    let kind = if trailers {
        Block::Trailers
    } else {
        Block::Head
    };
    send(&hpack::encode(kind, list).unwrap(), trailers)
}

fn equal(actual: Fields, expected: Fields) -> Option<u64> {
    match (actual, expected) {
        (Fields::Head(a), Fields::Head(b)) => {
            assert!(
                a.method == b.method
                    && a.scheme() == b.scheme()
                    && a.authority() == b.authority()
                    && a.target() == b.target()
            );
            assert!(a.headers().iter().eq(b.headers().iter()));
            assert_eq!(a.content_length, b.content_length);
            a.content_length
        }
        (Fields::Trailers(a), Fields::Trailers(b)) => {
            assert!(a.iter().eq(b.iter()));
            None
        }
        _ => panic!("wrong section kind"),
    }
}

pub fn exercise(mut bytes: &[u8]) {
    if bytes.len() > 4096 {
        return;
    }
    let mut rx = Receiver::start();
    let mut sections = 0;
    let mut total = 0u64;
    let mut length = None;
    while !bytes.is_empty() {
        let parsed = frame::decode(bytes);
        let result = rx.receive(bytes);
        if let Ok(Some((f, _))) = parsed {
            if f.kind == 1 && sections < 2 {
                let trailers = sections == 1;
                let kind = if trailers {
                    Block::Trailers
                } else {
                    Block::Head
                };
                match qpack::decode(kind, f.payload) {
                    Ok(list) => {
                        let expected = h2(&list, trailers);
                        if expected.is_none() || (trailers && length.is_some_and(|n| total != n)) {
                            assert_eq!(result.err(), Some(Error::Message));
                            return;
                        }
                        let (_, fields, rest) = result.unwrap().unwrap();
                        let n = equal(fields.unwrap(), expected.unwrap());
                        if !trailers {
                            length = n;
                        }
                        sections += 1;
                        assert!(rest.len() < bytes.len());
                        bytes = rest;
                        continue;
                    }
                    Err(qpack::Error::Limit) => {
                        assert_eq!(result.as_ref().err(), Some(&Error::ExcessiveLoad))
                    }
                    Err(_) => assert_eq!(result.as_ref().err(), Some(&Error::DecompressionFailed)),
                }
            }
        }
        match result {
            Ok(Some((frame, fields, rest))) => {
                assert!(fields.is_none() && rest.len() < bytes.len());
                if frame.kind == 0 {
                    assert_eq!(sections, 1);
                    total += frame.payload.len() as u64;
                    assert!(length.is_none_or(|n| total <= n));
                }
                bytes = rest;
            }
            Ok(None) => {
                assert_eq!(rx.finish(bytes), Err(Error::Frame));
                return;
            }
            Err(e) => {
                assert_eq!(rx.finish(&[]), Err(e));
                return;
            }
        }
    }
    let end = rx.finish(bytes);
    if sections == 0 {
        assert_eq!(end, Err(Error::Incomplete));
    } else if length.is_some_and(|n| n != total) {
        assert_eq!(end, Err(Error::Message));
    } else {
        assert_eq!(end, Ok(true));
        assert_eq!(rx.finish(bytes), Ok(false));
    }
}
