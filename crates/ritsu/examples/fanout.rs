//! Compare automatic balancing with an intentionally concentrated producer.
use ritsu::{LocalExecutor, Runtime};
use std::time::Instant;
const WIDTH: usize = 512;
const ROUNDS: usize = 12;

fn sample(rt: &Runtime, ex: &LocalExecutor, skew: bool) -> (u128, u128) {
    let submit = rt.spawner();
    let mut enqueue = 0;
    let start = Instant::now();
    for round in 0..ROUNDS {
        let t = Instant::now();
        let jobs: Vec<_> = (0..WIDTH)
            .map(|i| {
                let task = async move { std::hint::black_box((round, i)) };
                if skew {
                    submit.spawn_preferred(0, task)
                } else {
                    submit.spawn(task)
                }
                .unwrap()
            })
            .collect();
        enqueue += t.elapsed().as_nanos();
        ex.run_until(async {
            for (i, task) in jobs.into_iter().enumerate() {
                assert_eq!(task.await.unwrap(), (round, i));
            }
        });
    }
    (enqueue, start.elapsed().as_nanos())
}
fn main() {
    println!("workers,sample,workload,tasks,submit_ns,total_ns");
    let ex = LocalExecutor::new();
    for workers in [2, 4, 8] {
        let rt = Runtime::with_work_stealing(workers, WIDTH).unwrap();
        for iteration in 0..=10 {
            for skew in [iteration % 2 == 0, iteration % 2 != 0] {
                let (enqueue, total) = sample(&rt, &ex, skew);
                if iteration > 0 {
                    let kind = if skew { "skew" } else { "balanced" };
                    println!(
                        "{workers},{iteration},{kind},{},{enqueue},{total}",
                        WIDTH * ROUNDS
                    );
                }
            }
        }
    }
}
