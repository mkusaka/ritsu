//! Compare identical skewed submissions with fixed and movable placement.
#[path = "../tests/support/backends.rs"]
mod backends;
use ritsu::{LocalExecutor, Runtime};
use std::hint::black_box;
use std::time::Instant;

const WIDTH: usize = 256;

fn batch(rt: &Runtime, ex: &LocalExecutor) -> (u128, usize) {
    let spawner = rt.spawner();
    let start = Instant::now();
    let jobs: Vec<_> = (1..=WIDTH)
        .map(|seed| {
            spawner
                .spawn_preferred(0, async move {
                    let mut x = black_box(seed);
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
        for job in jobs {
            sum ^= job.await.unwrap();
        }
        sum
    });
    (start.elapsed().as_nanos(), checksum)
}

fn main() {
    #[cfg(target_has_atomic = "64")]
    if std::env::args().any(|arg| arg == "--tickets") {
        compare(
            Runtime::with_work_stealing(2, WIDTH).unwrap(),
            backends::ticket(2, WIDTH).unwrap(),
            "sample,stealing_ns,tickets_ns",
        );
        return;
    }
    compare(
        Runtime::new(2, WIDTH).unwrap(),
        Runtime::with_work_stealing(2, WIDTH).unwrap(),
        "sample,fixed_ns,stealing_ns",
    );
}

fn compare(reference: Runtime, candidate: Runtime, header: &str) {
    let ex = LocalExecutor::new();
    println!("{header}");
    for sample in 0..=10 {
        let (a, b) = if sample % 2 == 0 {
            (batch(&reference, &ex), batch(&candidate, &ex))
        } else {
            let b = batch(&candidate, &ex);
            (batch(&reference, &ex), b)
        };
        assert_eq!(a.1, b.1);
        if sample > 0 {
            println!("{sample},{},{}", a.0, b.0);
        }
    }
}
