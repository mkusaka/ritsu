//! A streamed request body against the bytes of a hostile server.
#![no_main]

#[path = "../../crates/ritsu-http/tests/common/mod.rs"]
mod common;
#[macro_use]
#[path = "../../crates/ritsu-http/tests/common/finish.rs"]
mod finish;
#[path = "../../crates/ritsu-http-proto/tests/common/properties.rs"]
mod properties;
#[path = "../../crates/ritsu-http/tests/common/upload.rs"]
mod upload;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    upload::exercise(data);
});
