//! A request to a server or a response to a client.
#![no_main]

#[path = "../../crates/ritsu-ws/tests/common/properties.rs"]
mod properties;

libfuzzer_sys::fuzz_target!(|data: &[u8]| properties::raw::handshake(data));
