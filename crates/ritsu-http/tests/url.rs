//! Generated and stored URLs, and hosts that ritsu-http-proto accepts.
#[path = "common/url.rs"]
mod url;

use proptest::prelude::*;
use ritsu_http::Url;
use url::{raw, url};

proptest! {
    #[test]
    fn urls_are_stable(
        base in "(https?|HTTPS?)://([a-z.-]{1,5}|\\[::[0-9a-f]{0,3}\\])(:[0-9]{0,5})?[ -~]{0,12}",
        reference in "(//|https?://|/|\\?)?[a-z./?:#@\\[\\]\\\\ -]{0,14}",
    ) {
        url(&base, &reference);
    }
}

#[test]
fn stored_fuzz_inputs_hold_every_property() {
    let corpus = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/corpus/http_url");
    let mut count = 0;
    for entry in std::fs::read_dir(corpus).unwrap() {
        raw(&std::fs::read(entry.unwrap().path()).unwrap());
        count += 1;
    }
    assert!(count > 0, "no stored input");
}

#[test]
fn a_url_has_the_hosts_of_a_message() {
    for host in [
        "[::1]",
        "[::]:80",
        "[2001:DB8::1]",
        "[::ffff:127.0.0.1]:",
        "a.b:8080",
    ] {
        assert!(Url::parse(&format!("http://{host}/")).is_ok(), "{host}");
    }
    for host in [
        "[]",
        "[x]",
        "[::1",
        "[::1]x",
        "[fe80::1%25en0]",
        "a:b",
        "a:80:80",
    ] {
        assert!(Url::parse(&format!("http://{host}/")).is_err(), "{host}");
    }
}
