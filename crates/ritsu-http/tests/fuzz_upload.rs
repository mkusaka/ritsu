//! The fuzz target http_upload on stored and changed inputs.
mod common;
#[macro_use]
#[path = "common/finish.rs"]
mod finish;
#[path = "../../ritsu-http-proto/tests/common/properties.rs"]
mod properties;
#[path = "common/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../../ritsu-check/src/rng.rs"]
mod rng;
#[path = "common/upload.rs"]
mod upload;

use std::collections::BTreeMap;

#[test]
fn an_upload_survives_any_answer() {
    let mut seen = BTreeMap::new();
    replay::replay("http_upload", 3000, |data| {
        for what in upload::exercise(data) {
            *seen.entry(what).or_insert(0) += 1;
        }
    });
    println!("{seen:?}");
    // The inputs still reach what they are for.
    for what in ["answered", "broken", "more", "refused"] {
        assert!(seen.contains_key(what), "no {what} in {seen:?}");
    }
}
