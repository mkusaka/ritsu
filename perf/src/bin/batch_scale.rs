//! Submission and end-to-end cost of external spawn batches.
#![forbid(unsafe_code)]
#[path = "../defaults_support.rs"]
mod support;

use std::{future::Future, hint::black_box, time::Instant};

const TASKS: usize = 8192;

async fn sample<H: Future<Output = Result<usize, E>>, E: std::fmt::Debug>(
    batch: usize,
    mut spawn: impl FnMut(usize) -> H,
) -> (u128, u128) {
    let mut joins = Vec::with_capacity(batch);
    let mut submit = 0;
    let mut total = 0;
    for i in 0..(TASKS * 2 / batch) {
        let start = Instant::now();
        for j in 0..batch {
            joins.push(spawn(j));
        }
        let launch = start.elapsed().as_nanos();
        for (j, join) in joins.drain(..).enumerate() {
            assert_eq!(join.await.unwrap(), j);
        }
        if i >= TASKS / batch {
            total += start.elapsed().as_nanos();
            submit += launch;
        }
    }
    (submit, total)
}

async fn ready(id: usize) -> usize {
    black_box(id)
}

fn main() {
    let mut labels = ["mutex-thread", "mutex-worker", "tokio"];
    println!("variant,round,batch,tasks,submit_ns,total_ns");
    for round in 0..9 {
        let mut sizes = [1, 16, 256];
        sizes.rotate_left(round % 3);
        for batch in sizes {
            for label in labels {
                let (submit, total) = if label == "tokio" {
                    let rt = support::tokio_runtime(2);
                    rt.block_on(sample(batch, |id| rt.spawn(ready(id))))
                } else {
                    let rt = support::ritsu_runtime(label, 2, 1024, false);
                    let spawner = rt.spawner();
                    let result = rt.block_on(sample(batch, |id| {
                        spawner.spawn(ready(id)).map_err(|e| e.kind()).unwrap()
                    }));
                    rt.shutdown();
                    result
                };
                println!("{label},{round},{batch},{TASKS},{submit},{total}");
            }
        }
        labels.rotate_left(1);
    }
}
