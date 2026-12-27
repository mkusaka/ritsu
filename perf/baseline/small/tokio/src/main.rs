//! Two workers, one task that sleeps once, and its join.
use std::time::Duration;
use tokio::{runtime::Builder, time::sleep};

fn main() {
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    let task = runtime.spawn(async { sleep(Duration::from_millis(1)).await });
    runtime.block_on(task).unwrap();
}
