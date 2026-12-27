//! A URL and a reference such as a Location field.
#![no_main]

#[path = "../../crates/ritsu-http/tests/common/url.rs"]
mod url;

libfuzzer_sys::fuzz_target!(|data: &[u8]| url::raw(data));
