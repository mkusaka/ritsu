#![no_main]
use libfuzzer_sys::fuzz_target;
use ritsu_http_proto::h3::qpack::{decode, encode, Block, Instructions};
#[path = "../../crates/ritsu-http-proto/src/h3/qpack/exercise.rs"]
mod exercise;

fuzz_target!(|data: &[u8]| exercise::exercise(data));
