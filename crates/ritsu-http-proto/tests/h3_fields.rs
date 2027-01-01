#![cfg(feature = "unstable-h3")]
use ritsu_http_proto::h3::{
    fields::{response, Fields, Receiver},
    frame,
    qpack::{self, Block, Field},
    Error,
};
use ritsu_http_proto::Method;

fn field(n: &str, v: &str) -> Field {
    Field {
        name: n.as_bytes().to_vec(),
        value: v.as_bytes().to_vec(),
        sensitive: n == "x-private",
    }
}

fn head() -> Vec<Field> {
    vec![
        field(":method", "POST"),
        field(":scheme", "https"),
        field(":path", "/a?q"),
        field(":authority", "example.org"),
    ]
}

fn wire(fields: &[Field]) -> Vec<u8> {
    frame::encode(1, &qpack::encode(Block::Head, fields).unwrap()).unwrap()
}

fn rejected(r: &mut Receiver, bytes: &[u8], expected: Error) {
    assert_eq!(r.receive(bytes).err(), Some(expected));
    assert_eq!(r.receive(&[]).err(), Some(expected));
    assert_eq!(r.finish(&[]), Err(expected));
}

#[test]
fn exact_frame_and_split_cookie() {
    let mut list = head();
    list.extend([
        field("host", "EXAMPLE.ORG"),
        field("content-length", "002, \t2"),
        field("te", "Trailers"),
        field("content-length", "2"),
        field("cookie", "a=1"),
        field("x-private", "hidden"),
        field("x-empty", ""),
        field("cookie", "b=2"),
    ]);
    let bytes = wire(&list);
    let mut stream = bytes.clone();
    stream.extend(frame::encode(0, b"ok").unwrap());
    stream.extend(wire(&[field("x-tail", "end")]));
    for cut in 0..bytes.len() {
        let mut r = Receiver::start();
        assert!(r.receive(&bytes[..cut]).unwrap().is_none());
        let Some((_, Some(Fields::Head(h)), tail)) = r.receive(&stream).unwrap() else {
            panic!()
        };
        assert_eq!(tail, &stream[bytes.len()..]);
        assert_eq!(h.method, Method::Post);
        assert_eq!(h.scheme(), "https");
        assert_eq!(h.target(), "/a?q");
        assert_eq!(h.authority(), "example.org");
        assert_eq!(h.content_length, Some(2));
        assert_eq!(h.headers().get_str("cookie"), Some("a=1; b=2"));
        assert_eq!(h.headers().get_str("x-empty"), Some(""));
        assert!(!format!("{:?}", h.headers()).contains("hidden"));
        let Some((data, None, tail)) = r.receive(tail).unwrap() else {
            panic!()
        };
        assert_eq!(data.payload, b"ok");
        let Some((_, Some(Fields::Trailers(t)), rest)) = r.receive(tail).unwrap() else {
            panic!()
        };
        assert_eq!(t.get_str("x-tail"), Some("end"));
        assert!(rest.is_empty());
        assert_eq!(r.finish(rest), Ok(true));
        assert_eq!(r.finish(rest), Ok(false));
    }
}

#[test]
fn required_unique_ordered_and_lexical() {
    let bad = |list: &[Field]| rejected(&mut Receiver::start(), &wire(list), Error::Message);
    for i in 0..4 {
        let mut list = head();
        list.remove(i);
        bad(&list);
        let mut list = head();
        list.push(list[i].clone());
        bad(&list);
    }
    for (i, v) in [
        (0, "CONNECT"),
        (0, "g et"),
        (1, "1"),
        (2, "*"),
        (2, "/#"),
        (2, ""),
        (3, "user@example.org"),
        (3, ":80"),
    ] {
        let mut list = head();
        list[i].value = v.as_bytes().to_vec();
        bad(&list);
    }
    bad(&[
        field(":method", "CONNECT"),
        field(":authority", "example.org:443"),
    ]);
    let mut list = head();
    list.insert(2, field("a", ""));
    bad(&list);
    for (n, v) in [
        (":protocol", "websocket"),
        (":status", "103"),
        ("Upper", "x"),
        ("x:y", "x"),
        ("", ""),
        ("connection", ""),
        ("proxy-connection", ""),
        ("transfer-encoding", "chunked"),
        ("keep-alive", ""),
        ("upgrade", ""),
        ("host", "other"),
        ("te", "gzip"),
        ("x", " x"),
        ("x", "x\t"),
        ("x", "a\nb"),
        ("x", "\0"),
        ("x", "\x7f"),
    ] {
        let mut list = head();
        list.push(field(n, v));
        bad(&list);
    }
    let mut list = head();
    list.pop();
    list.push(field("host", "example.org"));
    assert!(Receiver::start().receive(&wire(&list)).is_ok());
    list.push(field("host", "example.org"));
    bad(&list);
    assert!(!Error::Message.connection());
}

#[test]
fn unanimous_length_at_every_end() {
    for v in [
        "",
        "+2",
        "2,",
        ",2",
        "2,,2",
        "2, \t,2",
        "2 2",
        "2,3",
        "3",
        "18446744073709551616",
    ] {
        let mut list = head();
        list.extend([field("content-length", "2"), field("content-length", v)]);
        rejected(&mut Receiver::start(), &wire(&list), Error::Message);
    }
    let mut list = head();
    list.push(field("content-length", "2"));
    for n in 0..=3 {
        let mut r = Receiver::start();
        r.receive(&wire(&list)).unwrap();
        let data = frame::encode(0, &b"abc"[..n]).unwrap();
        if n > 2 {
            rejected(&mut r, &data, Error::Message);
        } else {
            r.receive(&data).unwrap();
            assert_eq!(
                r.finish(&[]),
                if n == 2 {
                    Ok(true)
                } else {
                    Err(Error::Message)
                }
            );
        }
    }
    let mut r = Receiver::start();
    r.receive(&wire(&list)).unwrap();
    rejected(&mut r, &wire(&[]), Error::Message);
}

#[test]
fn trailers_limits_and_error_scope() {
    for n in [
        ":path",
        "content-length",
        "host",
        "cookie",
        "te",
        "authorization",
    ] {
        let mut r = Receiver::start();
        r.receive(&wire(&head())).unwrap();
        rejected(&mut r, &wire(&[field(n, "0")]), Error::Message);
    }
    let mut r = Receiver::start();
    r.receive(&wire(&head())).unwrap();
    rejected(
        &mut r,
        &wire(&[field("x", &"a".repeat(8160))]),
        Error::ExcessiveLoad,
    );
    let mut r = Receiver::start();
    r.receive(&wire(&head())).unwrap();
    r.receive(&wire(&[])).unwrap();
    let invalid = frame::encode(1, &[1, 0]).unwrap();
    rejected(&mut r, &invalid, Error::Unexpected);
    rejected(&mut Receiver::start(), &invalid, Error::DecompressionFailed);
    assert_eq!(Error::DecompressionFailed as u64, 0x200);
    assert!(Error::DecompressionFailed.connection() && Error::ExcessiveLoad.connection());
    let mut block = vec![0, 0];
    block.extend([0xc1; 101]);
    rejected(
        &mut Receiver::start(),
        &frame::encode(1, &block).unwrap(),
        Error::ExcessiveLoad,
    );
    assert_eq!(Receiver::start().finish(&[1]), Err(Error::Frame));
}

#[test]
fn response_status_budget_and_trailers() {
    let list = [field(":status", "200"), field("x-private", "hidden")];
    let charge = list
        .iter()
        .map(|f| f.name.len() + f.value.len() + 32)
        .sum::<usize>() as u64;
    assert_eq!(
        response(Block::Head, &list, Some(charge - 1)),
        Err(Error::ExcessiveLoad)
    );
    let bytes = response(Block::Head, &list, Some(charge)).unwrap();
    let (f, rest) = frame::decode(&bytes).unwrap().unwrap();
    assert_eq!(f.kind, 1);
    assert!(rest.is_empty());
    assert!(qpack::decode(Block::Head, f.payload).unwrap() == list);
    assert!(response(Block::Trailers, &list[1..], None).is_ok());
    assert!(response(Block::Trailers, &list, None).is_err());
    assert!(response(Block::Head, &[], None).is_err());
    for s in ["101", "600", "2xx", "20"] {
        assert!(response(Block::Head, &[field(":status", s)], None).is_err());
    }
    for n in ["connection", "te", ":status", "Upper", "x:y"] {
        assert!(response(
            Block::Head,
            &[field(":status", "200"), field(n, "200")],
            None
        )
        .is_err());
    }
    assert!(response(
        Block::Head,
        &[field(":status", "204"), field("content-length", "0")],
        None
    )
    .is_err());
}
