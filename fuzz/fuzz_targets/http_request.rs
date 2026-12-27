//! Pipelined requests with their bodies, each encoded again.
#![no_main]

#[path = "../../crates/ritsu-http-proto/tests/common/properties.rs"]
mod properties;

libfuzzer_sys::fuzz_target!(|data: &[u8]| properties::raw::request(data));
