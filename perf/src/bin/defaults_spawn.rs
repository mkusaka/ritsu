//! Spawn and join batches on two workers for every backend, driver and
//! embedding limit. `outside` submits from a thread that is not a worker,
//! `inside` from a task on a worker. `ready` tasks finish in their first
//! poll, `yield` tasks wake themselves once.
#![forbid(unsafe_code)]
#[path = "../defaults_support.rs"]
mod support;
use ritsu::runtime::Spawner;
use std::{
    future::{poll_fn, Future},
    hint::black_box,
    task::Poll,
    time::Instant,
};
use tokio::runtime::Handle;

const BATCH: usize = 256;
const BATCHES: usize = 32;
const WARM: usize = 4;

fn job<const SIZE: usize>(id: usize, mut pending: bool) -> impl Future<Output = usize> + Send {
    let payload = [id as u8; SIZE];
    poll_fn(move |cx| {
        black_box(&payload);
        if pending {
            pending = false;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(id)
    })
}

async fn ritsu_batches<const SIZE: usize>(spawner: Spawner, pending: bool) -> u128 {
    let mut tasks = Vec::with_capacity(BATCH);
    let mut start = Instant::now();
    for batch in 0..WARM + BATCHES {
        if batch == WARM {
            start = Instant::now();
        }
        for id in 0..BATCH {
            let task = spawner.spawn(job::<SIZE>(id, pending));
            tasks.push(task.map_err(|e| e.kind()).unwrap());
        }
        for (id, task) in tasks.drain(..).enumerate() {
            assert_eq!(task.await.unwrap(), id);
        }
    }
    start.elapsed().as_nanos()
}

async fn tokio_batches<const SIZE: usize>(handle: Handle, pending: bool) -> u128 {
    let mut tasks = Vec::with_capacity(BATCH);
    let mut start = Instant::now();
    for batch in 0..WARM + BATCHES {
        if batch == WARM {
            start = Instant::now();
        }
        for id in 0..BATCH {
            tasks.push(handle.spawn(job::<SIZE>(id, pending)));
        }
        for (id, task) in tasks.drain(..).enumerate() {
            assert_eq!(task.await.unwrap(), id);
        }
    }
    start.elapsed().as_nanos()
}

fn sample<const SIZE: usize>(round: usize, label: &str, limit: Option<usize>) {
    for (place, body) in [
        ("outside", "ready"),
        ("outside", "yield"),
        ("inside", "ready"),
        ("inside", "yield"),
    ] {
        let pending = body == "yield";
        let nanos = if label == "tokio" {
            let runtime = support::tokio_runtime(2);
            let work = tokio_batches::<SIZE>(runtime.handle().clone(), pending);
            if place == "inside" {
                runtime.block_on(runtime.spawn(work)).unwrap()
            } else {
                runtime.block_on(work)
            }
        } else {
            let runtime = support::ritsu_runtime(label, 2, 1024, false, limit);
            let spawner = runtime.spawner();
            let work = ritsu_batches::<SIZE>(spawner.clone(), pending);
            let nanos = if place == "inside" {
                let task = spawner.spawn_on(0, work).map_err(|e| e.kind()).unwrap();
                runtime.block_on(task).unwrap()
            } else {
                runtime.block_on(work)
            };
            runtime.shutdown();
            nanos
        };
        println!(
            "{},{SIZE},{place},{body},{round},{:.1}",
            support::layout_name(label, limit),
            nanos as f64 / (BATCH * BATCHES) as f64
        );
    }
}

fn main() {
    let rounds = std::env::args().nth(1).map_or(11, |n| n.parse().unwrap());
    let mut layouts = support::LAYOUTS;
    println!("variant,capture,place,body,round,ns_per_task");
    for round in 0..rounds {
        for (label, limit) in layouts {
            sample::<0>(round, label, limit);
            sample::<1024>(round, label, limit);
            sample::<4096>(round, label, limit);
        }
        layouts.rotate_left(1);
    }
}
