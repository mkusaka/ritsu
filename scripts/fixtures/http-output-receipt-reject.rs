//! Compile-fail control for the standalone output receipt trial.
#[path = "http-output-receipt.rs"]
mod control;

use control::{Output, Receipt};

pub fn forged(output: &mut Output) {
    Receipt(output).finish();
}

pub fn stale(output: &mut Output) {
    let previous = output.receipt().unwrap();
    let next = output.write(std::future::pending());
    previous.skip_head_body();
    drop(next);
}
