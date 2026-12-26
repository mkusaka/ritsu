//! Separate pair creation and endpoint churn from steady payload transfer.
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box, time::Instant};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 65_536;

macro_rules! sample {
    ($round:expr,$case:literal,$engine:literal,$i:ident,$body:block) => {{
        let region=Region::new(GLOBAL);
        let start=Instant::now();
        for $i in 0..N $body
        let elapsed=start.elapsed().as_nanos();
        let stats=region.change();
        println!("{},{},{},{},{},{},{},{}",$case,$engine,$round,N,elapsed,stats.allocations,stats.bytes_allocated,stats.deallocations);
    }};
}

macro_rules! cases {
    ($round:expr,$engine:literal,$make:expr) => {{
        sample!($round, "new", $engine, _i, {
            drop(black_box($make));
        });
        sample!($round, "first", $engine, i, {
            let (tx, rx) = $make;
            tx.try_send(i).unwrap();
            assert_eq!(rx.try_recv().unwrap(), i);
        });
        let (tx, rx) = $make;
        sample!($round, "clone", $engine, _i, {
            drop(black_box(tx.clone()));
            drop(black_box(rx.clone()));
        });
        tx.try_send(0).unwrap();
        assert_eq!(rx.try_recv().unwrap(), 0);
        sample!($round, "transfer", $engine, i, {
            tx.try_send(i).unwrap();
            assert_eq!(rx.try_recv().unwrap(), i);
        });
    }};
}
macro_rules! single {
    ($round:expr,$engine:literal,$make:expr) => {{
        sample!($round, "new", $engine, _i, {
            drop(black_box($make));
        });
        sample!($round, "first", $engine, i, {
            let (mut tx, mut rx) = $make;
            black_box(&mut tx).try_send(i).unwrap();
            assert_eq!(rx.try_recv().unwrap(), i);
        });
        let (mut tx, mut rx) = $make;
        black_box(&mut tx).try_send(0).unwrap();
        assert_eq!(rx.try_recv().unwrap(), 0);
        sample!($round, "transfer", $engine, i, {
            tx.try_send(i).unwrap();
            assert_eq!(rx.try_recv().unwrap(), i);
        });
    }};
}
fn native(round: usize) {
    single!(round, "spsc", ritsu::channel::spsc::bounded::<usize>(1));
    single!(round, "mpsc", ritsu::channel::mpsc::bounded::<usize>(1));
    cases!(round, "ritsu", ritsu::channel::bounded::<usize>(1));
}
fn reference(round: usize) {
    cases!(round, "async-channel", async_channel::bounded::<usize>(1));
}
fn main() {
    println!("case,engine,round,iterations,elapsed_ns,allocations,bytes,frees");
    for round in 0..=12 {
        if round % 2 == 0 {
            native(round);
            reference(round);
        } else {
            reference(round);
            native(round);
        }
    }
}
