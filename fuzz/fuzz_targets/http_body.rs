//! A body of any framing without a head.
#![no_main]

#[path = "../../crates/ritsu-http-proto/tests/common/properties.rs"]
mod properties;

libfuzzer_sys::fuzz_target!(|data: &[u8]| properties::raw::body(data));
