//! The same head for the parsers of ritsu-ws and ritsu-http.
#![no_main]

#[path = "../../crates/ritsu-ws/tests/common/heads.rs"]
mod heads;

libfuzzer_sys::fuzz_target!(|data: &[u8]| heads::both(data));
