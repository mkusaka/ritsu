//! The production HTTP/2 connection against a scripted peer.
#![no_main]
// The driver is private. Include its source, as ritsu-compat does.
use ritsu_http::{BodyRate, Response, ServeConfig, ServerConfig};
#[path = "../../crates/ritsu-http/src/transport/futures.rs"]
#[allow(dead_code)]
mod transport;

#[allow(dead_code)]
mod native {
    include!("../../crates/ritsu-http/src/h2/mod.rs");
    pub mod peer {
        include!("../../crates/ritsu-http/src/h2/peer_tests.rs");
    }
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    native::peer::exercise(data);
});
