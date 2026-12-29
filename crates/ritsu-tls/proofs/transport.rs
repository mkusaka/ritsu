use vstd::prelude::*;
#[path = "../src/stream/steps.rs"]
mod steps;
fn main() {}

verus! {
fn retry_shutdown(mut closed: bool) {
    let first = steps::begin_close(&mut closed);
    let again = steps::begin_close(&mut closed);
    assert(!again);
}
}
