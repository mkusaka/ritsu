//! Compare a one-slot reuse cycle against the same storage with a Tokio permit.
use ritsu::io::BufferPool;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    hint::black_box,
    sync::{Arc, Mutex},
    time::Instant,
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
fn main() {
    println!("backend,bytes,round,cycles,total_ns,p50_ns,p99_ns,allocations");
    for size in [64, 4096, 65536] {
        let pool = BufferPool::new(1, size).unwrap();
        let slots = Arc::new(tokio::sync::Semaphore::new(1));
        let cache = Arc::new(Mutex::new(vec![vec![0u8; size]]));
        for round in 0..=7 {
            for i in 0..2 {
                let backend = if (i + round) % 2 == 0 {
                    "ritsu"
                } else {
                    "tokio"
                };
                let mut times = Vec::with_capacity(8192);
                let region = Region::new(GLOBAL);
                let start = Instant::now();
                for n in 0..8192 {
                    let before = Instant::now();
                    let use_buffer = |v: &mut [u8]| {
                        let index = black_box(n % size);
                        assert_eq!(v[index], 0);
                        v[index] = 99;
                        black_box(v);
                    };
                    if backend == "ritsu" {
                        let mut buf = pool.try_acquire().unwrap();
                        use_buffer(&mut buf);
                    } else {
                        let _permit = slots.clone().try_acquire_owned().unwrap();
                        let handle = cache.clone();
                        let mut buf = handle.lock().unwrap().pop().unwrap();
                        use_buffer(&mut buf);
                        buf.fill(0);
                        handle.lock().unwrap().push(buf);
                    }
                    times.push(before.elapsed().as_nanos());
                }
                let total = start.elapsed().as_nanos();
                let stats = region.change();
                times.sort_unstable();
                println!(
                    "{backend},{size},{round},8192,{total},{},{},{}",
                    times[4095], times[8110], stats.allocations
                );
            }
        }
    }
}
