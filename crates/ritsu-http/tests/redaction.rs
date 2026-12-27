//! Debug output must not contain credentials, however a value is formatted.
use ritsu_http::{proto::*, Error, Response, Url};
use std::fmt::Debug;

/// Appears in every secret below.
const SECRET: &str = "hunter2";

/// Fail if the secret is shown as text or as a list of numbers.
#[track_caller]
fn hides(value: &dyn Debug) -> String {
    let compact = format!("{value:?}");
    let pretty = format!("{value:#?}");
    let numbers = format!("{:?}", SECRET.as_bytes());
    let numbers = numbers.trim_matches(['[', ']']);
    let joined: String = pretty.split_whitespace().collect();
    for text in [&compact, &pretty] {
        assert!(!text.contains(SECRET), "{text}");
        assert!(!text.contains(numbers), "{text}");
    }
    assert!(!joined.contains(&numbers.replace(' ', "")), "{pretty}");
    compact
}

fn parse_request(text: &str) -> RequestHead {
    let mut parser = RequestParser::new(Limits::default());
    parser.parse(text.as_bytes()).unwrap().1.unwrap()
}

#[test]
fn credentials_in_known_fields_are_hidden() {
    for name in [
        "Authorization",
        "PROXY-AUTHORIZATION",
        "cookie",
        "Set-Cookie",
        "X-Api-Key",
        "X-Auth-Token",
        "X-CSRF-Token",
        "X-Amz-Security-Token",
        "X-Client-Secret",
        // Browsers can send a token with a WebSocket in no other field.
        "Sec-WebSocket-Protocol",
    ] {
        let head = parse_request(&format!(
            "GET / HTTP/1.1\r\nHost: a\r\n{name}: Bearer {SECRET}\r\nAccept: text/html\r\n\r\n"
        ));
        let text = hides(&head);
        assert!(text.contains(name) && text.contains("text/html"), "{text}");
        assert!(text.contains("<redacted>"), "{text}");

        let mut parser = ResponseParser::new(Limits::default());
        let input = format!("HTTP/1.1 200 OK\r\n{name}: {SECRET}\r\n\r\n");
        let head = parser.parse(input.as_bytes()).unwrap().1.unwrap();
        assert!(hides(&head).contains(name));
        // The application still sees the value.
        assert_eq!(head.headers.get_str(name), Some(SECRET));
    }
}

#[test]
fn a_marked_name_is_hidden_wherever_it_occurs() {
    let mut headers = Headers::from_pairs([("X-Tenant", SECRET), ("X-Plain", "shown")]).unwrap();
    assert!(format!("{headers:?}").contains(SECRET));
    headers.mark_sensitive("x-tenant");
    assert!(hides(&headers).contains("shown"));

    // The mark covers later fields and copies, and survives a removal.
    headers.append("X-TENANT", SECRET).unwrap();
    hides(&headers.clone());
    headers.remove("X-Tenant");
    headers.set("x-Tenant", SECRET).unwrap();
    hides(&headers);

    // It does not change what the list contains.
    let plain = Headers::from_pairs([("X-Plain", "shown"), ("x-Tenant", SECRET)]).unwrap();
    assert_eq!(headers, plain);
}

#[test]
fn queries_and_user_information_are_hidden() {
    for target in [
        format!("/callback?code={SECRET}"),
        format!("http://a/callback?x={SECRET}?y"),
    ] {
        let head = parse_request(&format!("GET {target} HTTP/1.1\r\nHost: a\r\n\r\n"));
        let text = hides(&head);
        assert!(text.contains("/callback?<redacted>"), "{text}");
        assert_eq!(head.target, target);
    }
    for (value, shown) in [
        (
            format!("https://b/x?token={SECRET}"),
            "https://b/x?<redacted>",
        ),
        (
            format!("https://b/x#token={SECRET}"),
            "https://b/x#<redacted>",
        ),
        (format!("https://u:{SECRET}@b/x"), "https://<redacted>@b/x"),
        (format!("//{SECRET}@b"), "//<redacted>@b"),
        (
            format!("https://u:{SECRET}@b?{SECRET}"),
            "https://<redacted>@b?<redacted>",
        ),
        ("/plain/a@b".to_owned(), "/plain/a@b"),
    ] {
        for name in ["Location", "content-location", "Referer"] {
            let headers = Headers::from_pairs([(name, &value)]).unwrap();
            let text = hides(&headers);
            assert!(text.contains(shown), "{text}");
        }
    }
    let url = Url::parse(&format!("https://a/x?key={SECRET}")).unwrap();
    assert!(hides(&url).contains("https://a/x?<redacted>"));
    // Display is the address itself, so that it can be parsed again.
    assert_eq!(Url::parse(&url.to_string()), Ok(url));
}

#[test]
fn values_cannot_forge_debug_output() {
    let headers = Headers::from_pairs([("X-A", b"\"}\\\xff".as_slice())]).unwrap();
    assert_eq!(format!("{headers:?}"), r#"{"X-A": "\"}\\\xff"}"#);
}

#[test]
fn unfinished_input_is_hidden() {
    let start = format!("GET /?{SECRET} HTTP/1.1\r\nCookie: {SECRET}\r\nX: {SECRET}");
    for end in [10, 14, start.len() - 10, start.len()] {
        let mut parser = RequestParser::new(Limits::default());
        parser.parse(&start.as_bytes()[..end]).unwrap();
        hides(&parser);
    }
    let mut parser = ResponseParser::new(Limits::default());
    let start = format!("HTTP/1.1 200 {SECRET}\r\nSet-Cookie: {SECRET}\r\nSet-Cookie: {SECRET}");
    parser.parse(&start.as_bytes()[..20]).unwrap();
    hides(&parser);
    parser.parse(&start.as_bytes()[20..]).unwrap();
    hides(&parser);

    let mut decoder = BodyDecoder::new(Framing::Chunked, Limits::default());
    let input = format!("0\r\nX-Token: {SECRET}\r\nX-Sum: {SECRET}");
    decoder.decode(input.as_bytes(), 9).unwrap();
    hides(&decoder);
}

#[test]
fn response_bodies_are_hidden() {
    let response = Response::text(Status::OK, SECRET);
    assert!(hides(&response).contains("7 bytes"));
}

#[test]
fn errors_do_not_quote_the_message() {
    for input in [
        format!("GET /?{SECRET} HTTP/9\r\n"),
        format!("GET / HTTP/1.1\r\nAuthorization : {SECRET}\r\n"),
        format!("GET / HTTP/1.1\r\nHost: {SECRET}@a\r\n\r\n"),
        format!("GET / HTTP/1.1\r\nHost: a\r\nContent-Length: {SECRET}\r\n\r\n"),
    ] {
        let mut parser = RequestParser::new(Limits::default());
        let error: Error = parser.parse(input.as_bytes()).unwrap_err().into();
        hides(&error);
        assert!(!error.to_string().contains(SECRET));
    }
    let error = Url::parse(&format!("http://u:{SECRET}@a/")).unwrap_err();
    assert!(!error.to_string().contains(SECRET));
}
