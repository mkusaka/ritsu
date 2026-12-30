//! A connection that echoes, compared with the reference decoder.
#![no_main]

#[path = "../../crates/ritsu-http/tests/common/mod.rs"]
mod common;
#[path = "../../crates/ritsu-ws/tests/common/properties.rs"]
mod properties;
#[path = "../../crates/ritsu-ws/tests/common/session.rs"]
mod session;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    session::exercise(data);
});
