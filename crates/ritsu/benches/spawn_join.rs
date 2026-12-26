//! Single-owner throughput smoke test. Includes allocation and result collection.
use ritsu::LocalExecutor;
use std::{hint::black_box, time::Instant};

fn main() {
    const WIDTH: usize = 256;
    const BATCHES: usize = 256;
    let ex = LocalExecutor::new();
    println!("sample,tasks,elapsed_ns");
    for sample in 0..=10 {
        let start = Instant::now();
        for _ in 0..BATCHES {
            let tasks: Vec<_> = (0..WIDTH)
                .map(|i| ex.spawn_local(async move { black_box(i) }))
                .collect();
            ex.run_until(async {
                for (i, task) in tasks.into_iter().enumerate() {
                    assert_eq!(task.await, Ok(i));
                }
            });
        }
        let elapsed = start.elapsed().as_nanos();
        if sample != 0 {
            println!("{sample},{},{elapsed}", WIDTH * BATCHES);
        }
    }
}
