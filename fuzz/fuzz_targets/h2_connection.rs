#![no_main]
#[path = "../../crates/ritsu-http-proto/tests/common/h2_connection.rs"]
mod properties;

libfuzzer_sys::fuzz_target!(|data: &[u8]| properties::exercise(data));
