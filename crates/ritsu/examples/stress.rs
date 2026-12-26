//! Fixed-owner workload probes. See docs/stress.md for measurement boundaries.
use ritsu::{Cancelled, LocalExecutor, Runtime};
use std::future::{pending, poll_fn};
use std::hint::black_box;
use std::sync::mpsc;
use std::task::Poll;
use std::time::{Duration, Instant};

const WIDTH: usize = 256;
const PROBES: usize = 10_000;
const TIMEOUT: Duration = Duration::from_secs(10);

fn remote_wakes(runtime: &Runtime, ex: &LocalExecutor) -> [u128; 3] {
    let (tx, rx) = mpsc::channel();
    let mut polls = 0;
    let job = runtime
        .spawner()
        .spawn_on(
            0,
            poll_fn(move |cx| {
                let entered = Instant::now();
                tx.send((entered, cx.waker().clone())).unwrap();
                if polls == PROBES {
                    Poll::Ready(())
                } else {
                    polls += 1;
                    Poll::Pending
                }
            }),
        )
        .unwrap();
    let (_, mut waker) = rx.recv_timeout(TIMEOUT).unwrap();
    let mut times = Vec::with_capacity(PROBES);
    for _ in 0..PROBES {
        let start = Instant::now();
        waker.wake();
        let (entered, next) = rx.recv_timeout(TIMEOUT).unwrap();
        times.push(entered.checked_duration_since(start).unwrap().as_nanos());
        waker = next;
    }
    ex.run_until(job).unwrap();
    times.sort_unstable();
    [500, 990, 999].map(|q| times[(PROBES * q).div_ceil(1000) - 1])
}

fn batch(runtime: &Runtime, ex: &LocalExecutor, skew: bool) -> (u128, usize) {
    let spawner = runtime.spawner();
    let start = Instant::now();
    let tasks: Vec<_> = (0..WIDTH)
        .map(|i| {
            let owner = if skew { 0 } else { i % 2 };
            spawner
                .spawn_on(owner, async move {
                    let mut x = black_box(i + 1);
                    for _ in 0..8192 {
                        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                        x ^= x >> 15;
                    }
                    black_box(x)
                })
                .unwrap()
        })
        .collect();
    let checksum = ex.run_until(async move {
        let mut sum = 0;
        for task in tasks {
            sum ^= task.await.unwrap();
        }
        sum
    });
    (start.elapsed().as_nanos(), checksum)
}

fn cancel(runtime: &Runtime, ex: &LocalExecutor) -> u128 {
    let mut group = runtime.group();
    let (tx, rx) = mpsc::channel();
    for _ in 0..WIDTH {
        let tx = tx.clone();
        group
            .spawn(async move {
                tx.send(()).unwrap();
                pending::<()>().await;
            })
            .unwrap();
    }
    drop(tx);
    for _ in 0..WIDTH {
        rx.recv_timeout(TIMEOUT).unwrap();
    }
    let start = Instant::now();
    group.abort_all();
    let results = ex.run_until(group.join_all());
    let elapsed = start.elapsed().as_nanos();
    assert_eq!(results.len(), WIDTH);
    assert!(results.iter().all(|r| *r == Err(Cancelled.into())));
    elapsed
}

fn main() {
    let runtime = Runtime::new(2, WIDTH).unwrap();
    let ex = LocalExecutor::new();
    println!("sample,wake_p50_ns,wake_p99_ns,wake_p999_ns,balanced_ns,skewed_ns,cancel_ns");
    for sample in 0..=10 {
        let [p50, p99, p999] = remote_wakes(&runtime, &ex);
        let (balanced, skewed) = if sample % 2 == 0 {
            (batch(&runtime, &ex, false), batch(&runtime, &ex, true))
        } else {
            let skewed = batch(&runtime, &ex, true);
            (batch(&runtime, &ex, false), skewed)
        };
        assert_eq!(balanced.1, skewed.1);
        let cancelled = cancel(&runtime, &ex);
        if sample != 0 {
            println!(
                "{sample},{p50},{p99},{p999},{},{},{cancelled}",
                balanced.0, skewed.0
            );
        }
    }
}
