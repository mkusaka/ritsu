//! The fuzz target ws_opened on stored and changed inputs.
#[path = "../../ritsu-http/tests/common/mod.rs"]
mod common;
#[macro_use]
#[path = "../../ritsu-http/tests/common/finish.rs"]
mod finish;
#[path = "common/opened.rs"]
mod opened;
#[path = "common/properties.rs"]
mod properties;
#[path = "../../ritsu-http/tests/common/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../../ritsu-check/src/rng.rs"]
mod rng;
#[path = "common/session.rs"]
#[allow(dead_code)]
mod session;

use std::collections::BTreeMap;

#[test]
fn opened_sessions_match_the_reference_decoder() {
    let mut seen = BTreeMap::new();
    replay::replay("ws_opened", 1500, |data| {
        for what in opened::exercise(data) {
            *seen.entry(what).or_insert(0) += 1;
        }
    });
    println!("{seen:?}");
    // The inputs still reach what they are for.
    for what in [
        "closed",
        "closed first",
        "early",
        "echo",
        "halves",
        "http",
        "lost",
        "own",
        "pong",
        "refused",
        "whole",
    ] {
        assert!(seen.contains_key(what), "no {what} in {seen:?}");
    }
}
