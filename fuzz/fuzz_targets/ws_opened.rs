//! An echoing connection from its opening handshake, compared with the
//! reference decoder.
#![no_main]

#[path = "../../crates/ritsu-http/tests/common/mod.rs"]
mod common;
#[macro_use]
#[path = "../../crates/ritsu-http/tests/common/finish.rs"]
mod finish;
#[path = "../../crates/ritsu-ws/tests/common/opened.rs"]
mod opened;
#[path = "../../crates/ritsu-ws/tests/common/properties.rs"]
mod properties;
#[path = "../../crates/ritsu-ws/tests/common/session.rs"]
#[allow(dead_code)]
mod session;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    opened::exercise(data);
});
