//! The fuzz target compat_budget on stored and changed inputs.
#[path = "common/budget.rs"]
mod budget;
#[path = "../../ritsu-http/tests/common/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../../ritsu-check/src/rng.rs"]
mod rng;

use std::collections::BTreeMap;

#[test]
fn a_spent_budget_never_confuses_answers() {
    let mut seen = BTreeMap::new();
    replay::replay("compat_budget", 1500, |data| {
        for what in budget::exercise(data) {
            *seen.entry(what).or_insert(0) += 1;
        }
    });
    println!("{seen:?}");
    // The inputs still reach what they are for.
    for what in [
        "answered",
        "answered without budget",
        "close",
        "cut",
        "length",
        "refused",
        "stale",
        "stale without budget",
    ] {
        assert!(seen.contains_key(what), "no {what} in {seen:?}");
    }
}
