//! A busy worker enters the kernel when the other one holds the shared event queue, but only if
//! they share a CPU. With a queue of its own it looks there, which is a system call already. CI runs this with one CPU and with two.
#![cfg(all(
    feature = "replacement-candidate",
    feature = "counters",
    target_os = "linux",
    not(miri)
))]
use ritsu_core_proto::{metrics::workers, runtime::Builder, unix::UnixStream};
use std::{
    thread,
    time::{Duration, Instant},
};

fn entries() -> u64 {
    let counts = workers().into_iter().flat_map(|(_, counts)| counts);
    counts
        .filter(|(name, _)| *name == "kernel_entries")
        .map(|(_, count)| count)
        .sum()
}

#[test]
fn a_busy_worker_enters_the_kernel_only_without_a_cpu_for_the_other() {
    let cpus = thread::available_parallelism().unwrap().get();
    for owned in [false, true] {
        let runtime = Builder::new(2)
            .replacement_candidate(owned)
            .build()
            .unwrap();
        let before = entries();
        let busy = runtime.spawn(async {
            let end = Instant::now() + Duration::from_millis(200);
            while Instant::now() < end {
                let turn = Instant::now();
                while turn.elapsed() < Duration::from_micros(100) {}
                ritsu::coop::yield_now().await;
            }
        });
        // It waits for a socket all the time, so that a worker sleeps in the event queue.
        let (mut reader, writer) = UnixStream::pair().unwrap();
        let waits = runtime.spawn(async move { reader.read_exact(&mut [0]).await.is_err() });
        runtime.block_on(busy).unwrap();
        let count = entries() - before;
        assert_eq!(
            count > 0,
            cpus < 2 && !owned,
            "cpus={cpus} owned={owned} count={count}"
        );
        drop(writer);
        assert!(runtime.block_on(waits).unwrap());
    }
}
