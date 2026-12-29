#![no_main]
#[path = "../../crates/ritsu-http-proto/tests/common/h3_request.rs"]
mod properties;

libfuzzer_sys::fuzz_target!(|data: &[u8]| properties::exercise(data));
