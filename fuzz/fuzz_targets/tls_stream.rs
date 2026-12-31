//! An established TLS stream against damaged, late and missing records.
#![no_main]

#[path = "../../crates/ritsu-tls/tests/common/mod.rs"]
mod common;
#[macro_use]
#[path = "../../crates/ritsu-http/tests/common/finish.rs"]
mod finish;
#[path = "../../crates/ritsu-tls/tests/common/records.rs"]
mod records;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    records::exercise(data);
});
