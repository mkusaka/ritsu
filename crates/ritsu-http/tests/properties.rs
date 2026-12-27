//! Generated messages for the properties that the fuzz targets check too.
//!
//! PROPTEST_CASES sets the number of cases. A failing case is shrunk and stored
//! in properties.regressions, which runs first and belongs into the repository.
#[path = "common/properties.rs"]
mod properties;

use properties::{body, messages, url, Delivery, TIGHT};
use proptest::{
    collection::vec,
    prelude::*,
    test_runner::{Config, FileFailurePersistence},
};
use ritsu_http::proto::{Framing, Limits, RequestParser, ResponseParser};

fn config() -> Config {
    Config {
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..Config::default()
    }
}

fn delivery() -> impl Strategy<Value = Delivery> {
    let limits = prop_oneof![
        3 => Just(Limits::default()),
        1 => Just(TIGHT),
    ];
    let cuts = prop_oneof![vec(0..4u8, 0..5), vec(0..60u8, 0..5)];
    (limits, cuts).prop_map(|(limits, cuts)| Delivery::new(limits, &cuts))
}

/// Concatenate generated parts.
fn joined(parts: impl Strategy<Value = Vec<Vec<u8>>>) -> impl Strategy<Value = Vec<u8>> {
    parts.prop_map(|parts| parts.concat())
}

fn text(pattern: &'static str) -> impl Strategy<Value = Vec<u8>> {
    pattern.prop_map(String::into_bytes)
}

/// A field without effect on the framing, or a value that comes close to it.
fn field() -> impl Strategy<Value = Vec<u8>> {
    let value = prop_oneof![
        text("[ -~\t]{0,20}"),
        // Bytes above ASCII are allowed and opaque.
        vec(
            prop_oneof![Just(b' '), 0x21..=0x7e_u8, 0x80..=0xff_u8],
            0..10
        ),
    ];
    let other = (text("[a-zA-Z0-9!#$%&'*+.^_`|~-]{1,8}:"), value)
        .prop_map(|(name, value)| [name, value].concat());
    prop_oneof![
        6 => other,
        1 => text("(Connection|connection|CONNECTION): ?(close|keep-alive|upgrade)(, x)?"),
        1 => text("(Upgrade|upgrade|TE|Trailer|Keep-Alive): ?[a-z]{1,9}"),
        1 => text("(If-None-Match|if-none-match): ?((W/)?\"[a-z,]{0,3}\",? ?){0,3}\\*?"),
        1 => text("(Expect|EXPECT): 100-continue"),
    ]
    .prop_map(|line| [&line[..], b"\r\n"].concat())
}

fn data() -> impl Strategy<Value = Vec<u8>> {
    vec(any::<u8>(), 0..40)
}

fn chunks() -> impl Strategy<Value = Vec<u8>> {
    let extension = "(;[a-z]{1,3}(=([a-z]{1,3}|\"([ -!#-\\[\\]-~]|\\\\[ -~]){0,4}\"))?){0,2}";
    let chunk = (vec(any::<u8>(), 1..30), 0..3usize, extension, any::<bool>()).prop_map(
        |(data, zeros, extension, upper)| {
            let zeros = "0".repeat(zeros);
            let size = match upper {
                true => format!("{zeros}{:X}{extension}\r\n", data.len()),
                false => format!("{zeros}{:x}{extension}\r\n", data.len()),
            };
            [size.as_bytes(), &data, b"\r\n"].concat()
        },
    );
    let trailers = joined(vec(text("[a-z]{1,4}-[a-z]{1,4}:[ -~]{0,9}\r\n"), 0..3));
    (
        joined(vec(chunk, 0..4)),
        text("0{1,3}"),
        extension,
        trailers,
    )
        .prop_map(|(chunks, zero, extension, trailers)| {
            let end = [&zero[..], extension.as_bytes(), b"\r\n"].concat();
            [&chunks[..], &end, &trailers, b"\r\n"].concat()
        })
}

/// The end of a head with a matching body, and sometimes no framing.
fn framed() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        Just(b"\r\n".to_vec()),
        data().prop_map(|data| {
            let head = format!("Content-Length: {}\r\n\r\n", data.len());
            [head.as_bytes(), &data].concat()
        }),
        chunks().prop_map(|body| [&b"Transfer-Encoding: chunked\r\n\r\n"[..], &body].concat()),
    ]
}

fn request() -> impl Strategy<Value = Vec<u8>> {
    let start = prop_oneof![
        8 => text("(GET|POST|HEAD|PUT|x-Y) /[!-\"$-~]{0,12} HTTP/1\\.1\r\nHost: a(:80)?\r\n"),
        1 => text("OPTIONS \\* HTTP/1\\.1\r\nHOST:a\r\n"),
        1 => text("CONNECT a:443 HTTP/1\\.1\r\nHost: a:443\r\n"),
        1 => text("GET http://b(/[a-z?]{0,5})? HTTP/1\\.1\r\nHost: b\r\n"),
    ];
    let blank = text("(\r\n)?");
    let fields = joined(vec(field(), 0..5));
    let modern = (blank, start, fields, framed())
        .prop_map(|(blank, start, fields, rest)| [blank, start, fields, rest].concat());
    // Host is optional here and chunks do not exist.
    let old = text("GET /[a-z?]{0,5} HTTP/1\\.0\r\n(Host: c\r\n)?(X:y\r\n)?\r\n");
    prop_oneof![9 => modern, 1 => old]
}

fn response() -> impl Strategy<Value = Vec<u8>> {
    let start = text("HTTP/1\\.[01] (100|101|200|204|205|304|404|599)( [ -~]{0,9})?\r\n");
    let fields = joined(vec(field(), 0..5));
    (start, fields, framed()).prop_map(|(start, fields, rest)| [start, fields, rest].concat())
}

/// Overwrite, remove or insert a few bytes, preferably meaningful ones.
fn damaged(input: impl Strategy<Value = Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
    let byte = prop_oneof![
        proptest::sample::select(b"\r\n :;,\"\\\t\x000f/".to_vec()),
        any::<u8>(),
    ];
    let change = (any::<proptest::sample::Index>(), 0..3u8, byte);
    (input, vec(change, 0..4)).prop_map(|(mut input, changes)| {
        for (at, kind, byte) in changes {
            if input.is_empty() {
                break;
            }
            let at = at.index(input.len());
            match kind {
                0 => input[at] = byte,
                1 => drop(input.remove(at)),
                _ => input.insert(at, byte),
            }
        }
        input
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn valid_requests_survive_splits_and_encoding(
        inputs in vec(request(), 1..4),
        cuts in vec(0..60u8, 0..5),
    ) {
        let delivery = Delivery::new(Limits::default(), &cuts);
        let outcome = messages::<RequestParser>(&inputs.concat(), &delivery);
        // The generator must keep producing what the parser accepts.
        prop_assert_eq!(outcome.error, None);
        prop_assert_eq!(outcome.messages.len(), inputs.len());
        prop_assert!(outcome.messages.iter().all(|message| message.complete));
    }

    #[test]
    fn damaged_requests_have_one_meaning(
        input in damaged(joined(vec(request(), 1..4))),
        delivery in delivery(),
    ) {
        messages::<RequestParser>(&input, &delivery);
    }

    #[test]
    fn responses_have_one_meaning(
        input in damaged(joined(vec(response(), 1..4))),
        delivery in delivery(),
    ) {
        messages::<ResponseParser>(&input, &delivery);
    }

    #[test]
    fn bodies_have_one_meaning(
        input in damaged((chunks(), data()).prop_map(|(body, rest)| [body, rest].concat())),
        framing in prop_oneof![
            4 => Just(Framing::Chunked),
            1 => Just(Framing::UntilClose),
            1 => (0..50u64).prop_map(Framing::Length),
        ],
        delivery in delivery(),
    ) {
        body(&input, framing, &delivery);
    }

    #[test]
    fn urls_are_stable(
        base in "(https?|HTTPS?)://([a-z.-]{1,5}|\\[::[0-9a-f]{0,3}\\])(:[0-9]{0,5})?[ -~]{0,12}",
        reference in "(//|https?://|/|\\?)?[a-z./?:#@\\[\\]\\\\ -]{0,14}",
    ) {
        url(&base, &reference);
    }
}
