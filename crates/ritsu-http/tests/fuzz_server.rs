//! The fuzz target http_server on stored and changed inputs.
mod common;
#[path = "../../ritsu-http-proto/tests/common/properties.rs"]
mod properties;
#[path = "common/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../../ritsu-check/src/rng.rs"]
mod rng;
#[path = "common/server.rs"]
mod server;

use std::collections::BTreeMap;

#[test]
fn responses_match_the_requests_for_every_split() {
    let mut seen = BTreeMap::new();
    replay::replay("http_server", 2000, |data| {
        for status in server::exercise(data) {
            *seen.entry(status).or_insert(0) += 1;
        }
    });
    println!("{seen:?}");
    // The inputs still reach what they are for.
    for status in [200, 400, 413, 417, 501] {
        assert!(seen.contains_key(&status), "no {status} in {seen:?}");
    }
}
