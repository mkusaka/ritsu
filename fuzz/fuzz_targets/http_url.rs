//! A URL and a reference such as a Location field.
#![no_main]

#[path = "../../crates/ritsu-http/tests/common/properties.rs"]
mod properties;

libfuzzer_sys::fuzz_target!(|data: &[u8]| properties::raw::url(data));
