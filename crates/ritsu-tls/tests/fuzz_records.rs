//! The fuzz target tls_stream on stored and changed inputs.
mod common;
#[macro_use]
#[path = "../../ritsu-http/tests/common/finish.rs"]
mod finish;
#[path = "common/records.rs"]
mod records;
#[path = "../../ritsu-http/tests/common/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../../ritsu-check/src/rng.rs"]
mod rng;

use std::collections::BTreeMap;

#[test]
fn plaintext_is_whole_or_the_stream_fails() {
    let mut seen = BTreeMap::new();
    replay::replay("tls_stream", 300, |data| {
        for what in records::exercise(data) {
            *seen.entry(what).or_insert(0) += 1;
        }
    });
    println!("{seen:?}");
    // The inputs still reach what they are for.
    for what in [
        "closed",
        "cut",
        "damaged",
        "echo",
        "key updates",
        "no handshake",
        "truncated",
    ] {
        assert!(seen.contains_key(what), "no {what} in {seen:?}");
    }
}
