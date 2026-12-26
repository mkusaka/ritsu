//! Warmed driver cost of adopting a new socket pair without payload I/O.
#![forbid(unsafe_code)]
#[cfg(target_os = "linux")]
fn main() {
    use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
    use std::{alloc::System, os::unix::net::UnixStream, time::Instant};
    #[global_allocator]
    static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
    const N: usize = 4096;
    macro_rules! run {
        ($tag:literal,$driver:path,$round:expr) => {{
            let mut times = Vec::with_capacity(N);
            let mut region = Region::new(GLOBAL);
            for i in 0..N + 128 {
                let (a, b) = UnixStream::pair().unwrap();
                if i == 128 {
                    region.reset();
                }
                let start = Instant::now();
                let a = <$driver>::new(a).unwrap();
                let b = <$driver>::new(b).unwrap();
                std::hint::black_box((&a, &b));
                drop((a, b));
                if i >= 128 {
                    times.push(start.elapsed().as_nanos());
                }
            }
            let stats = region.change();
            times.sort_unstable();
            println!(
                "{},{},{N},{},{},{},{}",
                $tag,
                $round,
                times[N / 2],
                times[N * 99 / 100],
                stats.allocations,
                stats.bytes_allocated
            );
        }};
    }
    println!("client,round,pairs,p50_ns,p99_ns,allocations,bytes");
    for round in 0..8 {
        if round % 2 == 0 {
            run!("ritsu", ritsu::io::Async<UnixStream>, round);
            run!("async-io", async_io::Async<UnixStream>, round);
        } else {
            run!("async-io", async_io::Async<UnixStream>, round);
            run!("ritsu", ritsu::io::Async<UnixStream>, round);
        }
    }
}
#[cfg(not(target_os = "linux"))]
fn main() {}
