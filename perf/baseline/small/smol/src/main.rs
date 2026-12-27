//! One task on the global executor that sleeps once, and its join. The number
//! of workers comes from SMOL_THREADS.
use smol::Timer;
use std::time::Duration;

fn main() {
    let task = smol::spawn(Timer::after(Duration::from_millis(1)));
    smol::block_on(task);
}
