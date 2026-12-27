//! Metadata latency while one general worker is occupied.
use ritsu::{blocking, fs::FileSystem, LocalExecutor};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    num::NonZeroUsize,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn main() {
    blocking::set_max_threads(NonZeroUsize::new(1).unwrap());
    let runtime = |limit| {
        tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(limit)
            .build()
            .unwrap()
    };
    let one = runtime(1);
    let two = runtime(2);
    let local = LocalExecutor::new();
    let names = ["general", "shared", "tokio1", "tokio2"];
    println!("engine,round,occupied,elapsed_ns,allocations,bytes");
    for round in 0..=40 {
        for offset in 0..4 {
            let engine = (offset + round) % 4;
            let rt = if engine == 2 { &one } else { &two };
            for occupied in [false, true] {
                let (started, wait) = mpsc::sync_channel(0);
                let handle = rt.handle().clone();
                let hold = move || {
                    started.send(()).unwrap();
                    thread::sleep(Duration::from_millis(25));
                };
                let worker = occupied.then(|| {
                    thread::spawn(move || {
                        if engine < 2 {
                            LocalExecutor::new()
                                .run_until(blocking::spawn(hold))
                                .unwrap();
                        } else {
                            // Enter the same Tokio runtime as the metadata probe.
                            handle.block_on(async {
                                tokio::task::spawn_blocking(hold).await.unwrap()
                            });
                        }
                    })
                });
                if occupied {
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                let path = std::env::temp_dir();
                let region = Region::new(GLOBAL);
                let start = Instant::now();
                let metadata = match engine {
                    0 => local
                        .run_until(blocking::spawn(move || std::fs::metadata(path)))
                        .unwrap(),
                    1 => local.run_until(FileSystem::shared().metadata(path)),
                    _ => rt.block_on(async {
                        tokio::task::spawn_blocking(move || std::fs::metadata(path))
                            .await
                            .unwrap()
                    }),
                };
                let elapsed = start.elapsed().as_nanos();
                let counts = region.change();
                assert!(metadata.unwrap().is_dir());
                if let Some(worker) = worker {
                    worker.join().unwrap();
                }
                println!(
                    "{},{round},{occupied},{elapsed},{},{}",
                    names[engine], counts.allocations, counts.bytes_allocated
                );
            }
        }
    }
}
