//! External submission to the first instruction of the future.
//! An idle gap is a workload choice, not evidence that the worker parked.
#![forbid(unsafe_code)]
#[path = "../defaults_support.rs"]
mod support;
use std::{
    sync::mpsc::{sync_channel, SyncSender},
    thread,
    time::{Duration, Instant},
};

const WARM: usize = 20;
const N: usize = 201;

fn measure<H>(gap: u64, mut spawn: impl FnMut(SyncSender<u128>, Instant) -> H) -> Vec<u128> {
    let (tx, rx) = sync_channel(1);
    let mut samples = Vec::with_capacity(N);
    for i in 0..WARM + N {
        if gap != 0 {
            thread::sleep(Duration::from_micros(gap));
        }
        let sender = tx.clone();
        let task = spawn(sender, Instant::now());
        let nanos = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(task);
        if i >= WARM {
            samples.push(nanos);
        }
    }
    samples
}

async fn report(tx: SyncSender<u128>, start: Instant) {
    let elapsed = start.elapsed().as_nanos();
    tx.send(elapsed).unwrap();
}

fn main() {
    let mut labels = ["mutex-thread", "mutex-worker", "tokio"];
    println!("variant,round,gap_us,sample,first_poll_ns");
    for round in 0..9 {
        let mut gaps = [0, 2000];
        gaps.rotate_left(round % 2);
        for gap in gaps {
            for label in labels {
                let samples = if label == "tokio" {
                    let rt = support::tokio_runtime(1);
                    measure(gap, |tx, t| rt.spawn(report(tx, t)))
                } else {
                    let rt = support::ritsu_runtime(label, 1, 1024, false);
                    let spawner = rt.spawner();
                    let times = measure(gap, |tx, t| {
                        spawner.spawn(report(tx, t)).map_err(|e| e.kind()).unwrap()
                    });
                    rt.shutdown();
                    times
                };
                for (index, nanos) in samples.iter().enumerate() {
                    println!("{label},{round},{gap},{index},{nanos}");
                }
            }
        }
        labels.rotate_left(1);
    }
}
