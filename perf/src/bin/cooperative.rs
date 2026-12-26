//! Compare local tasks at the same explicit 64-operation yield interval.
//! The automatic Ritsu variant charges each operation instead.
use std::{hint::black_box, time::Instant};
const N: usize = 64;
const OPS: usize = 4096;

async fn work<const MODE: usize>() -> usize {
    let mut sum = 0;
    for i in 0..OPS {
        if MODE == 2 {
            ritsu::coop::checkpoint().await;
        } else if i != 0 && i % 64 == 0 {
            if MODE == 0 {
                tokio::task::yield_now().await;
            } else {
                ritsu::coop::yield_now().await;
            }
        }
        sum += black_box(i);
    }
    sum
}
fn main() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    let ex = ritsu::compact::Executor::with_capacity(N);
    println!("round,variant,ns");
    for round in 0..=12 {
        for pos in 0..3 {
            let mode = (round + pos) % 3;
            let start = Instant::now();
            let sum = if mode == 0 {
                local.block_on(&rt, async {
                    let jobs: Vec<_> = (0..N)
                        .map(|_| tokio::task::spawn_local(work::<0>()))
                        .collect();
                    let mut sum = 0;
                    for job in jobs {
                        sum += job.await.unwrap();
                    }
                    sum
                })
            } else {
                ex.run_until(async {
                    let jobs: Vec<_> = (0..N)
                        .map(|_| {
                            if mode == 1 {
                                ex.spawn_local(work::<1>())
                            } else {
                                ex.spawn_local(work::<2>())
                            }
                        })
                        .collect();
                    let mut sum = 0;
                    for job in jobs {
                        sum += job.await.unwrap();
                    }
                    sum
                })
            };
            let elapsed = start.elapsed().as_nanos();
            assert_eq!(sum, N * OPS * (OPS - 1) / 2);
            if round != 0 {
                println!(
                    "{round},{},{elapsed}",
                    ["tokio_yield", "compact_yield", "compact_charge"][mode]
                );
            }
        }
    }
}
