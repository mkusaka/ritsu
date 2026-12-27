//! Exercise the actual endpoint types with identical asynchronous drivers.
//! Timestamps include backpressure from the first send attempt to receive.
use ritsu::{
    channel::{self as mpmc, mpsc, spsc},
    LocalExecutor,
};
use std::{sync::Barrier, thread, time::Instant};

const TOTAL: usize = 16_384;
type Message = (usize, usize, Instant);

fn endpoints<T: Clone>(endpoint: T, count: usize) -> Vec<T> {
    let mut copies = Vec::with_capacity(count);
    for _ in 1..count {
        copies.push(endpoint.clone());
    }
    copies.push(endpoint);
    copies
}

#[path = "../worker_cpu.rs"]
mod worker_cpu;

macro_rules! sample {
    ($kind:ident,$engine:literal,$round:expr,$capacity:expr,$tx:expr,$rx:expr) => {{
        let senders = $tx;
        let receivers = $rx;
        let writers = senders.len();
        let readers = receivers.len();
        let ready = &Barrier::new(writers + readers + 1);
        let go = &Barrier::new(writers + readers + 1);
        let (start, observations) = thread::scope(|scope| {
            #[allow(unused_mut)]
            for (id, mut sender) in senders.into_iter().enumerate() {
                scope.spawn(move || {
                    worker_cpu::bind_worker("RITSU_CHANNEL_CPUS", id);
                    let driver = LocalExecutor::new();
                    ready.wait();
                    go.wait();
                    driver.run_until(async {
                        for sequence in 0..TOTAL / writers {
                            sender.send((id, sequence, Instant::now())).await.unwrap();
                        }
                    });
                });
            }
            let mut workers = Vec::new();
            #[allow(unused_mut)]
            for (id, mut receiver) in receivers.into_iter().enumerate() {
                workers.push(scope.spawn(move || {
                    worker_cpu::bind_worker("RITSU_CHANNEL_CPUS", writers + id);
                    let driver = LocalExecutor::new();
                    let mut log = Vec::with_capacity(TOTAL / readers);
                    ready.wait();
                    go.wait();
                    driver.run_until(async {
                        for _ in 0..TOTAL / readers {
                            let (id, sequence, sent) = receiver.recv().await.unwrap();
                            log.push((
                                id,
                                sequence,
                                Instant::now().duration_since(sent).as_nanos(),
                            ));
                        }
                    });
                    (Instant::now(), log)
                }));
            }
            ready.wait();
            let start = Instant::now();
            go.wait();
            (
                start,
                workers
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .collect::<Vec<_>>(),
            )
        });
        let mut seen = vec![false; TOTAL];
        let mut latency = Vec::with_capacity(TOTAL);
        let mut finish = start;
        for (end, log) in observations {
            finish = finish.max(end);
            let mut last = vec![None; writers];
            for (id, sequence, ns) in log {
                assert!(sequence < TOTAL / writers);
                let slot = id * (TOTAL / writers) + sequence;
                assert!(!seen[slot]);
                seen[slot] = true;
                assert!(last[id].is_none_or(|v| v < sequence));
                last[id] = Some(sequence);
                latency.push(ns);
            }
        }
        assert!(seen.into_iter().all(|v| v));
        latency.sort_unstable();
        let percentile = |p: usize| latency[(TOTAL * p).div_ceil(1000) - 1];
        println!(
            "{},{},{},{},{},{},{},{},{},{},{}",
            stringify!($kind),
            $engine,
            $round,
            $capacity,
            writers,
            readers,
            TOTAL,
            finish.duration_since(start).as_nanos(),
            percentile(500),
            percentile(990),
            percentile(999)
        );
    }};
}

macro_rules! compare {
    ($only:expr,$round:expr,$capacity:expr,$kind:ident,$senders:expr,$receivers:expr,$writers:expr,$readers:expr) => {{
        let native = || {
            let (tx, rx) = $kind::bounded::<Message>($capacity);
            sample!(
                $kind,
                "ritsu",
                $round,
                $capacity,
                ($senders)(tx),
                ($receivers)(rx)
            );
        };
        let reference = || {
            let (tx, rx) = async_channel::bounded::<Message>($capacity);
            sample!(
                $kind,
                "async-channel",
                $round,
                $capacity,
                endpoints(tx, $writers),
                endpoints(rx, $readers)
            );
        };
        if let Some(kind) = $only {
            if kind == stringify!($kind) && $capacity == 1 {
                native();
            }
        } else if $round % 2 == 0 {
            native();
            reference();
        } else {
            reference();
            native();
        }
    }};
}

fn main() {
    println!(
        "kind,engine,round,capacity,writers,readers,messages,elapsed_ns,p50_ns,p99_ns,p999_ns"
    );
    // Isolate one capacity-one run for process CPU and affinity checks.
    let only = std::env::args().nth(1);
    if let Some(name) = only.as_deref() {
        assert!(matches!(name, "spsc" | "mpsc" | "mpmc"));
    }
    for round in 0..=if only.is_some() { 0 } else { 8 } {
        for capacity in [1, 64] {
            compare!(
                only.as_deref(),
                round,
                capacity,
                spsc,
                |t| vec![t],
                |r| vec![r],
                1,
                1
            );
            compare!(
                only.as_deref(),
                round,
                capacity,
                mpsc,
                |t| endpoints(t, 4),
                |r| vec![r],
                4,
                1
            );
            compare!(
                only.as_deref(),
                round,
                capacity,
                mpmc,
                |t| endpoints(t, 4),
                |r| endpoints(r, 4),
                4,
                4
            );
        }
    }
}
