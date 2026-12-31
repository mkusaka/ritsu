//! The fuzz target http_reference on stored and changed inputs.
#[path = "common/reference.rs"]
mod reference;
#[path = "../../ritsu-http/tests/common/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../../ritsu-check/src/rng.rs"]
mod rng;

use std::collections::BTreeMap;

#[test]
fn accepted_messages_mean_the_same_to_httparse() {
    let mut seen = BTreeMap::new();
    replay::replay("http_reference", 100_000, |data| {
        *seen.entry(reference::exercise(data)).or_insert(0) += 1;
    });
    println!("{seen:?}");
    // The inputs still reach what they are for.
    for what in [
        "body",
        "partial",
        "partial body",
        "refused",
        "request",
        "response",
    ] {
        assert!(seen.contains_key(what), "no {what} in {seen:?}");
    }
}
