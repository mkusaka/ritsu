//! A blocking worker fed by async producers. Arrival delay includes
//! sender backpressure and the queue residence time of each message.
use ritsu::LocalExecutor;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, collections::VecDeque, sync::Barrier, thread, time::Instant};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const TOTAL: usize = 16_384;
type Message = (usize, usize, Instant);

macro_rules! receive {
    (single, $rx:ident,$recv:ident,$cap:expr,$accept:ident) => {{
        for _ in 0..TOTAL {
            $accept($rx.$recv().unwrap());
        }
        TOTAL
    }};
    (native, $rx:ident,$recv:ident,$cap:expr,$accept:ident) => {{
        let mut buffer = VecDeque::new();
        let mut calls = 0;
        let mut remaining = TOTAL;
        while remaining > 0 {
            $rx.recv_batch_blocking(&mut buffer).unwrap();
            calls += 1;
            remaining -= buffer.len();
            buffer.drain(..).for_each(&mut $accept);
        }
        calls
    }};
    (tokio, $rx:ident,$recv:ident,$cap:expr,$accept:ident) => {{
        let mut buffer = Vec::new();
        let mut calls = 0;
        let mut remaining = TOTAL;
        while remaining > 0 {
            let n = $rx.blocking_recv_many(&mut buffer, $cap);
            assert!(n > 0);
            calls += 1;
            remaining -= n;
            buffer.drain(..).for_each(&mut $accept);
        }
        calls
    }};
    (reference, $rx:ident,$recv:ident,$cap:expr,$accept:ident) => {{
        let mut buffer = Vec::new();
        let mut calls = 0;
        let mut remaining = TOTAL;
        while remaining > 0 {
            buffer.push($rx.recv_blocking().unwrap());
            while buffer.len() < $cap {
                match $rx.try_recv() {
                    Ok(item) => buffer.push(item),
                    Err(_) => break,
                }
            }
            calls += 1;
            remaining -= buffer.len();
            buffer.drain(..).for_each(&mut $accept);
        }
        calls
    }};
}

macro_rules! sample {
    ($engine:literal,$round:expr,$producers:expr,$capacity:expr,$channel:expr,$recv:ident,$mode:ident) => {{
        let (tx, mut rx) = $channel;
        let rx = &mut rx;
        let ready = &Barrier::new($producers + 1);
        let go = &Barrier::new($producers + 1);
        let done = &Barrier::new($producers + 1);
        let mut next = vec![0; $producers];
        let mut delays = Vec::with_capacity(TOTAL);
        let (elapsed, stats, calls) = thread::scope(|scope| {
            for id in 0..$producers {
                let tx = tx.clone();
                scope.spawn(move || {
                    let driver = LocalExecutor::new();
                    ready.wait();
                    go.wait();
                    driver.run_until(async {
                        for i in 0..TOTAL / $producers {
                            tx.send((id, i, Instant::now())).await.unwrap();
                        }
                    });
                    done.wait();
                });
            }
            drop(tx);
            ready.wait();
            let region = Region::new(GLOBAL);
            let start = Instant::now();
            go.wait();
            let mut accept = |(id, i, submitted): Message| {
                delays.push(submitted.elapsed().as_nanos());
                assert_eq!(i, next[id]);
                next[id] += 1;
            };
            let calls = receive!($mode, rx, $recv, $capacity, accept);
            let result = (start.elapsed().as_nanos(), region.change(), calls);
            done.wait();
            result
        });
        assert!(next.iter().all(|&n| n == TOTAL / $producers));
        delays.sort_unstable();
        let quantile = |p: usize| delays[(TOTAL * p).div_ceil(1000) - 1];
        println!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            $engine,
            $round,
            $producers,
            $capacity,
            TOTAL,
            elapsed,
            quantile(500),
            quantile(950),
            quantile(990),
            quantile(999),
            delays[TOTAL - 1],
            stats.allocations,
            stats.bytes_allocated,
            calls
        );
    }};
}
fn main() {
    println!("engine,round,producers,capacity,items,elapsed_ns,p50_ns,p95_ns,p99_ns,p999_ns,max_ns,allocations,bytes,calls");
    for round in 0..=8 {
        for producers in [1, 4] {
            for capacity in [1, 64] {
                let cases = if capacity == 1 { 3 } else { 6 };
                for index in 0..cases {
                    match (index + round) % cases {
                        0 => sample!(
                            "ritsu",
                            round,
                            producers,
                            capacity,
                            ritsu::channel::bounded::<Message>(capacity),
                            recv_blocking,
                            single
                        ),
                        1 => sample!(
                            "async-channel",
                            round,
                            producers,
                            capacity,
                            async_channel::bounded::<Message>(capacity),
                            recv_blocking,
                            single
                        ),
                        2 => sample!(
                            "tokio",
                            round,
                            producers,
                            capacity,
                            tokio::sync::mpsc::channel::<Message>(capacity),
                            blocking_recv,
                            single
                        ),
                        3 => sample!(
                            "ritsu-batch",
                            round,
                            producers,
                            capacity,
                            ritsu::channel::bounded::<Message>(capacity),
                            recv_blocking,
                            native
                        ),
                        4 => sample!(
                            "async-channel-drain",
                            round,
                            producers,
                            capacity,
                            async_channel::bounded::<Message>(capacity),
                            recv_blocking,
                            reference
                        ),
                        _ => sample!(
                            "tokio-batch",
                            round,
                            producers,
                            capacity,
                            tokio::sync::mpsc::channel::<Message>(capacity),
                            blocking_recv,
                            tokio
                        ),
                    }
                }
            }
        }
    }
}
