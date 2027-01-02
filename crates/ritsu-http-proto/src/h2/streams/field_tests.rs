use super::*;
use crate::Method;
use alloc::{format, vec};

const HEAD: &[(&str, &str)] = &[
    (":method", "POST"),
    (":scheme", "https"),
    (":path", "/a%20b?q"),
    (":authority", "example.org"),
];

fn pack(pairs: &[(&str, &str)]) -> Vec<u8> {
    let fields: Vec<_> = pairs
        .iter()
        .map(|(name, value)| hpack::Field {
            name: name.as_bytes().to_vec(),
            value: value.as_bytes().to_vec(),
            sensitive: *name == "x-private",
        })
        .collect();
    hpack::encode(hpack::Block::Head, &fields).unwrap()
}

fn frame(id: u32, flags: u8, bytes: &[u8]) -> Frame<'_> {
    Frame {
        stream: id,
        flags,
        len: bytes.len(),
        payload: Payload::Headers(bytes),
    }
}

#[test]
fn decoded_head_and_trailers() {
    let mut s = Streams::new(8);
    let key = s.key(1);
    let bytes = pack(
        &[
            &HEAD[..3],
            &[
                ("host", "example.org"),
                ("content-length", "2, 2"),
                ("te", "Trailers"),
                ("cookie", "a=1"),
                ("x-private", "secret"),
                ("cookie", "b=2"),
            ],
        ]
        .concat(),
    );
    let (action, fields) = s.receive(frame(1, 4, &bytes), true).unwrap();
    assert_eq!(action, Action::Open(key, false));
    let Some(Fields::Head(head)) = fields else {
        panic!()
    };
    assert_eq!(head.method, Method::Post);
    assert_eq!(head.authority(), "example.org");
    assert_eq!(head.target(), "/a%20b?q");
    assert_eq!(head.content_length, Some(2));
    assert_eq!(head.headers().get_str("cookie"), Some("a=1; b=2"));
    assert!(!format!("{:?}", head.headers()).contains("secret"));
    let mut copy = head.headers().clone();
    copy.append("tail", "ok").unwrap();
    assert_eq!(copy.get_str("tail"), Some("ok"));
    assert!(!format!("{copy:?}").contains("secret"));
    let data = Frame {
        stream: 1,
        flags: 8,
        len: 5,
        payload: Payload::Data(b"ok"),
    };
    assert_eq!(
        s.receive(data, true).unwrap().0,
        Action::Data(key, b"ok", false)
    );
    let b = pack(&[("x-tail", "yes")]);
    let (action, fields) = s.receive(frame(1, 5, &b), false).unwrap();
    assert_eq!(action, Action::Trailers(key));
    let Some(Fields::Trailers(h)) = fields else {
        panic!()
    };
    assert_eq!(h.get_str("x-tail"), Some("yes"));
}

#[test]
fn empty_last_crumb_keeps_the_checked_writer_trim_and_order() {
    let mut s = Streams::new(0);
    let bytes = pack(&[HEAD, &[("cookie", ""), ("x", "v"), ("cookie", "")]].concat());
    let (_, Some(Fields::Head(head))) = s.receive(frame(1, 5, &bytes), true).unwrap() else {
        panic!()
    };
    assert_eq!(
        head.headers().iter().collect::<Vec<_>>(),
        [("x", &b"v"[..]), ("cookie", b";")]
    );
}

#[test]
fn a_binary_connection_value_resets_only_its_stream() {
    let mut bytes = pack(HEAD);
    // Literal without indexing, new name and non-UTF-8 value.
    bytes.extend_from_slice(b"\x00\x0aconnection\x01\xff");
    let mut s = Streams::new(0);
    assert_eq!(
        s.receive(frame(1, 4, &bytes), true).unwrap().0,
        Action::Reset(1, Error::Protocol)
    );
    assert!(s
        .receive(frame(3, 4, &pack(HEAD)), true)
        .unwrap()
        .1
        .is_some());
}

#[test]
fn malformed_fields_are_stream_errors() {
    let mut cases = vec![
        HEAD[1..].to_vec(),
        [HEAD, &[("content-length", "1"), ("content-length", "2")]].concat(),
        HEAD[..3].to_vec(),
        vec![(":method", "CONNECT"), (":authority", "[::1]")],
        vec![
            (":method", "CONNECT"),
            (":authority", "x:443"),
            (":scheme", "https"),
        ],
    ];
    for pair in [
        (":path", "/"),
        (":protocol", "websocket"),
        (":status", "200"),
        ("x:Y", "z"),
        ("Upper", "a"),
        ("x", "a\0b"),
        ("x", "b\n"),
        ("x", " a"),
        ("x", "b\t"),
        ("connection", ""),
        ("proxy-connection", ""),
        ("upgrade", ""),
        ("transfer-encoding", "chunked"),
        ("keep-alive", ""),
        ("te", "gzip"),
        ("host", "different"),
        ("content-length", "+2"),
        ("content-length", "18446744073709551616"),
        ("content-length", "1,2"),
    ] {
        cases.push([HEAD, &[pair]].concat());
    }
    for (index, value) in [
        (0, ""),
        (1, "1https"),
        (2, "*"),
        (2, "https://bad"),
        (2, "/#frag"),
        (3, "user@host"),
    ] {
        let mut head = HEAD.to_vec();
        head[index].1 = value;
        cases.push(head);
    }
    cases.push([&HEAD[..3], &[("x", "v"), HEAD[3]]].concat());
    for pairs in cases {
        let mut s = Streams::new(0);
        let bytes = pack(&pairs);
        let (action, fields) = s.receive(frame(1, 4, &bytes), true).unwrap();
        assert_eq!(action, Action::Reset(1, Error::Protocol), "{pairs:?}");
        assert!(fields.is_none());
    }
    let mut s = Streams::new(0);
    let bytes = pack(&[(":method", "CONNECT"), (":authority", "[::1]:443")]);
    assert_eq!(
        s.receive(frame(1, 4, &bytes), true).unwrap().0,
        Action::NotImplemented(s.key(1))
    );
}

#[test]
fn regular_and_cookie_fields_keep_the_same_text_boundary() {
    for middle in 0..=255 {
        let value = [b'a', middle, b'b'];
        for name in ["x", "cookie"] {
            let mut bytes = pack(HEAD);
            bytes.extend([0, name.len() as u8]);
            bytes.extend(name.as_bytes());
            bytes.push(value.len() as u8);
            bytes.extend(value);
            let mut s = Streams::new(0);
            let (action, fields) = s.receive(frame(1, 5, &bytes), true).unwrap();
            if middle == b'\t' || (32..=126).contains(&middle) || middle >= 128 {
                let Some(Fields::Head(head)) = fields else {
                    panic!("{name} {middle}")
                };
                assert_eq!(head.headers().get(name), Some(value.as_slice()));
            } else {
                assert_eq!(action, Action::Reset(1, Error::Protocol));
                assert!(fields.is_none());
            }
        }
    }
}

#[test]
fn content_length_checked_at_each_possible_end() {
    for n in [0, 1, 3] {
        let mut s = Streams::new(0);
        let b = pack(&[HEAD, &[("content-length", "2")]].concat());
        let a = s
            .receive(frame(1, if n == 0 { 5 } else { 4 }, &b), true)
            .unwrap()
            .0;
        let action = if n == 0 {
            a
        } else {
            let data = Frame {
                stream: 1,
                flags: 1,
                len: n,
                payload: Payload::Data(&b"abc"[..n]),
            };
            s.receive(data, true).unwrap().0
        };
        assert_eq!(action, Action::Reset(1, Error::Protocol));
        assert_eq!(s.grant(None), MIB - INITIAL + n as u32);
    }
    for (flags, tail, len) in [
        (4, ("x", "yes"), "0"),
        (5, ("x", "yes"), "1"),
        (5, (":path", "/"), "0"),
        (5, ("content-length", "0"), "0"),
        (5, ("authorization", "x"), "0"),
        (5, ("cookie", "a=1"), "0"),
    ] {
        let mut s = Streams::new(0);
        let b = pack(&[HEAD, &[("content-length", len)]].concat());
        s.receive(frame(1, 4, &b), true).unwrap();
        assert_eq!(
            s.receive(frame(1, flags, &pack(&[tail])), true).unwrap().0,
            Action::Reset(1, Error::Protocol)
        );
    }
}

#[test]
fn refused_and_late_heads_still_update_hpack() {
    let mut s = Streams::new(0);
    // Indexed literal :authority = x at index 62; reuse it after refusal.
    let first = [0x82, 0x87, 0x84, 0x41, 1, b'x'];
    assert_eq!(
        s.receive(frame(1, 0, &first[..4]), false).unwrap().0,
        Action::None
    );
    let f = Frame {
        stream: 1,
        flags: 4,
        len: 2,
        payload: Payload::Continuation(&first[4..]),
    };
    assert_eq!(
        s.receive(f, false).unwrap().0,
        Action::Reset(1, Error::Refused)
    );
    assert_eq!(
        s.receive(frame(1, 4, &[0x41, 1, b'y']), true).unwrap().0,
        Action::None
    );
    for (id, index, expected) in [(3, 0xbe, "y"), (5, 0xbf, "x")] {
        let b = [0x82, 0x87, 0x84, index];
        let (_, fields) = s.receive(frame(id, 5, &b), true).unwrap();
        let Some(Fields::Head(h)) = fields else {
            panic!()
        };
        assert_eq!(h.authority(), expected);
    }
    assert!(matches!(
        s.receive(frame(1, 4, &[0x80]), false),
        Err(Error::Compression)
    ));
    let mut s = Streams::new(1);
    assert!(matches!(
        s.receive(frame(1, 4, &[0x82; 101]), false),
        Err(Error::EnhanceYourCalm)
    ));
}
