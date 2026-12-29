#![no_main]
#[path = "../../crates/ritsu-http/tests/common/mod.rs"]
mod common;

use common::{within, Script, Step};
use ritsu_tls::{Accepting, Unsplit};

// ClientHello acceptance must not depend on transport fragmentation.
fn accepted(data: &[u8], chunk: usize) -> bool {
    let (stream, _) = Script::new(data.chunks(chunk).map(|bytes| Step::Data(bytes.to_vec())));
    within(Accepting::read(Unsplit(stream))).is_ok()
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    assert_eq!(accepted(data, usize::MAX), accepted(data, 127));
});
