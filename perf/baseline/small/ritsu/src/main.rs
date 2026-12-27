//! Two workers, one task that sleeps once, and its join.
use ritsu::{time::sleep, Runtime};
use std::time::Duration;

fn main() {
    let runtime = Runtime::new(2, 1024).unwrap();
    let task = runtime.spawn(sleep(Duration::from_millis(1)));
    runtime.block_on(task.ok().unwrap()).unwrap();
}
