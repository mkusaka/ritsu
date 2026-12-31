//! HTTP/1 heads and chunked bodies, compared with httparse.
#![no_main]

#[path = "../../crates/ritsu-http-proto/tests/common/reference.rs"]
mod reference;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    reference::exercise(data);
});
