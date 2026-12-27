//! Frames of a peer, compared with a second decoder and encoded again.
#![no_main]

#[path = "../../crates/ritsu-ws/tests/common/properties.rs"]
mod properties;

libfuzzer_sys::fuzz_target!(|data: &[u8]| properties::raw::frames(data));
