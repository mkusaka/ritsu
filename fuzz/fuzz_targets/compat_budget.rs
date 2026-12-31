//! HTTP/1.1 over FromTokio in a Tokio task that runs out of budget.
#![no_main]

#[path = "../../crates/ritsu-compat/tests/common/budget.rs"]
mod budget;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    budget::exercise(data);
});
