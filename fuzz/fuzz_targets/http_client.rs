//! Two requests of a client against connections with hostile bytes and redirects.
#![no_main]

#[path = "../../crates/ritsu-http/tests/common/mod.rs"]
mod common;
use common::within;

#[path = "../../crates/ritsu-http/tests/common/client.rs"]
mod client;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    client::raw(data);
});
