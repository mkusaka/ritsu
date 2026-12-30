//! The fuzz target ws_session on stored and changed inputs.
#[path = "../../ritsu-http/tests/common/mod.rs"]
mod common;
#[path = "common/properties.rs"]
mod properties;
#[path = "../../ritsu-http/tests/common/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../../ritsu-check/src/rng.rs"]
mod rng;
#[path = "common/session.rs"]
mod session;

use std::collections::BTreeMap;

#[test]
fn sessions_match_the_reference_decoder() {
    let mut seen = BTreeMap::new();
    replay::replay("ws_session", 4000, |data| {
        for what in session::exercise(data) {
            *seen.entry(what).or_insert(0) += 1;
        }
    });
    println!("{seen:?}");
    // The inputs still reach what they are for.
    for what in ["closed", "closed first", "echo", "lost", "pong", "refused"] {
        assert!(seen.contains_key(what), "no {what} in {seen:?}");
    }
}
