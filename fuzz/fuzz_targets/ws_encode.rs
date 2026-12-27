//! Any sequence of frames that a program tries to send.
#![no_main]

#[path = "../../crates/ritsu-ws/tests/common/properties.rs"]
mod properties;

libfuzzer_sys::fuzz_target!(|data: &[u8]| properties::raw::sequence(data));
