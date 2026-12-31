//! The stored inputs of the fuzz target http_client.
#[path = "common/client.rs"]
mod client;
mod common;

use client::{raw, Exchange};
use common::within;
use ritsu_http::Scheme;
use std::{collections::BTreeMap, fs};

#[test]
fn stored_fuzz_inputs_hold_every_property() {
    let corpus = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/corpus/http_client");
    let mut seen = BTreeMap::new();
    for entry in fs::read_dir(corpus).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let summary = |e: &Exchange| {
            let secure = e.origin.scheme() == Scheme::Https;
            let scheme = if secure { "https://" } else { "" };
            let target = format!("{scheme}{}{}", e.origin.authority(), e.request.target);
            format!("{} {} {target}", e.connection, e.request.method.as_str())
        };
        let mut data = fs::read(&path).unwrap();
        let log = raw(&data);
        // Interrupted reads may cost a connection, but no property.
        data[0] &= !64;
        raw(&data);
        seen.insert(name, log.iter().map(summary).collect::<Vec<_>>().join(", "));
    }
    // The inputs still reach what they are for. Each request has the number of its connection.
    let expected = [
        ("bodiless", "1 GET a/1, 1 GET a/2"),
        ("bodiless_with_body", "1 GET a/1, 2 GET a/2"),
        ("close_in_second_line", "1 GET a/1, 2 GET a/2"),
        ("connection", "1 GET a/1, 1 GET a/2"),
        ("head", "1 HEAD a/1, 1 GET a/2"),
        ("interim", "1 GET a/1, 1 GET a/2"),
        ("no_repeat", "1 GET a/1, 1 POST a/2"),
        ("no_repeat_partial", "1 GET a/1, 1 GET a/2"),
        ("redirect", "1 GET a/1, 2 GET b/x, 1 GET a/2, 3 GET a/2"),
        (
            "redirect_back",
            "1 GET a/1, 2 GET b/, 1 GET a/3, 3 GET a/3, 3 GET a/2",
        ),
        ("redirect_body", "1 POST a/1, 1 GET a/2, 2 GET a/2"),
        (
            "redirect_down",
            "1 GET https://a/1, 1 GET https://a/2, 2 GET https://a/2",
        ),
        (
            "redirect_loop",
            "1 GET a/1, 1 GET a/x, 1 GET a/x, 1 GET a/x, 1 GET a/2, 1 GET a/x",
        ),
        (
            "redirect_post",
            "1 POST a/1, 2 GET b/x, 1 GET a/2, 3 GET a/2",
        ),
        ("redirect_refused", "1 GET a/1, 1 GET a/2"),
        ("redirect_same_origin", "1 GET a/1, 1 GET a/x?y, 1 GET a/2"),
        ("redirect_unread", "1 GET a/1, 2 GET a/x, 2 GET a/2"),
        (
            "redirect_up",
            "1 GET a/1, 2 GET https://a/, 1 GET a/2, 3 GET a/2",
        ),
        ("repeat", "1 GET a/1, 1 GET a/2, 2 GET a/2"),
        ("reuse", "1 GET a/1, 1 GET a/2"),
        ("split", "1 GET a/1, 1 GET a/2"),
        ("stray", "1 GET a/1, 2 GET a/2"),
        ("stray_connection", "1 GET a/1"),
        ("stray_same_read", "1 GET a/1, 2 GET a/2"),
        ("switch", "1 GET a/1, 2 GET a/2"),
        ("truncated", "1 GET a/1, 2 GET a/2"),
        ("unflushed", "1 GET a/1, 2 GET a/2"),
        ("until_close", "1 GET a/1, 2 GET a/2"),
    ];
    for (name, expected) in expected {
        assert_eq!(seen[name], expected, "{name}");
    }
}
