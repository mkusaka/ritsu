//! Equal-capacity MPSC bursts and short-lived pairs without suspension.
#![forbid(unsafe_code)]
use ritsu::internal::mailbox::{channel, CAPACITY};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box, time::Instant};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const COUNT: usize = 8192;

macro_rules! burst {
    ($tx:ident,$rx:ident,$i:ident,$width:ident) => {{
        let base = black_box($i * $width);
        for j in 0..$width {
            $tx.try_send(base + j).unwrap();
        }
        for j in 0..$width {
            assert_eq!($rx.try_recv().unwrap(), base + j);
        }
    }};
}
macro_rules! sample {
    ($engine:literal,$pair:expr,$round:ident,$width:ident) => {{
        let (tx, mut rx) = $pair;
        for cold in [true, false] {
            let region = Region::new(GLOBAL);
            let start = Instant::now();
            if cold {
                for i in 0..COUNT {
                    let (tx, mut rx) = $pair;
                    burst!(tx, rx, i, $width);
                }
            } else {
                for i in 0..COUNT {
                    burst!(tx, rx, i, $width);
                }
            }
            let elapsed = start.elapsed().as_nanos();
            let delta = region.change();
            println!(
                "{},{},{},{},{},{},{},{}",
                $engine,
                $round,
                cold,
                $width,
                COUNT,
                elapsed,
                delta.allocations,
                delta.bytes_allocated
            );
        }
    }};
}
fn main() {
    println!("engine,round,cold,width,iterations,elapsed_ns,allocations,bytes");
    for width in [1, CAPACITY] {
        for round in 0..13 {
            let a = || sample!("ritsu", channel(), round, width);
            let b = || sample!("tokio", tokio::sync::mpsc::channel(CAPACITY), round, width);
            if round % 2 == 0 {
                a();
                b()
            } else {
                b();
                a()
            }
        }
    }
}
