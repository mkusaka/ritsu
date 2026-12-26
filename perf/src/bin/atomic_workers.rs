//! Joined ready-task latency for equal admission limits. One controller
//! submits either round-robin jobs or movable work at the same inbox.
use ritsu::{runtime::SpawnErrorKind, LocalExecutor, Runtime};
use std::{hint::black_box, time::Instant};

const BATCH: usize = 128;
const ROUNDS: usize = 64;
fn measure(name: &str, rt: &Runtime, workers: usize, round: usize, hot: bool) {
    let pool = rt.spawner();
    let ex = LocalExecutor::new();
    let mut jobs = Vec::with_capacity(BATCH);
    let mut retries = 0usize;
    let start = Instant::now();
    for _ in 0..ROUNDS {
        for i in 0..BATCH {
            loop {
                let future = async move { black_box(i) };
                match if hot {
                    pool.spawn_preferred(0, future)
                } else {
                    pool.spawn(future)
                } {
                    Ok(job) => {
                        jobs.push(job);
                        break;
                    }
                    Err(e) if e.kind() == SpawnErrorKind::Full => {
                        retries += 1;
                        std::thread::yield_now();
                    }
                    Err(e) => panic!("{e:?}"),
                }
            }
        }
        for (id, job) in jobs.drain(..).enumerate() {
            assert_eq!(ex.run_until(job), Ok(id));
        }
    }
    println!(
        "{name},{workers},{hot},{round},{},{retries},{}",
        BATCH * ROUNDS,
        start.elapsed().as_nanos()
    );
}
fn main() {
    println!("backend,workers,hot,round,tasks,retries,ns");
    for workers in [1, 2, 4] {
        for hot in [false, true] {
            if hot && workers == 1 {
                continue;
            }
            for round in 0..=9 {
                let mut variants = [
                    (
                        "inline",
                        Runtime::with_inline_tasks as fn(usize, usize) -> _,
                    ),
                    ("atomic", Runtime::with_atomic_stealing),
                    ("slots", Runtime::with_atomic_slots),
                ];
                variants.rotate_left(round % 3);
                for (name, build) in variants {
                    let rt = build(workers, BATCH).unwrap();
                    measure(name, &rt, workers, round, hot);
                    rt.shutdown();
                }
            }
        }
    }
}
