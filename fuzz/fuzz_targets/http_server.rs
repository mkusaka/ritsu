#![no_main]
#[path = "../../crates/ritsu-http/tests/common/mod.rs"]
mod common;
#[path = "../../crates/ritsu-http-proto/tests/common/properties.rs"]
mod properties;
#[path = "../../crates/ritsu-http/tests/common/server.rs"]
mod server;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    server::exercise(data);
});
