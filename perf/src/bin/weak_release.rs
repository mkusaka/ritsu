//! Count exact storage retained by escaped weak cancellation rights after
//! every worker has stopped. The measurement includes no handle-vector drop.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{runtime::AbortHandle, LocalExecutor, Runtime};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, hint::black_box};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 256;

fn main() {
    println!("layout,capture,rights_per_job,jobs,first_release,final_release,final_bytes");
    for clones in [1, 16] {
        trial::<0>(clones);
        trial::<4096>(clones);
    }
}

fn trial<const SIZE: usize>(clones: usize) {
    for (layout, start, compact) in [
        (
            "separate",
            backends::ticket as fn(usize, usize) -> std::io::Result<Runtime>,
            false,
        ),
        ("inline", backends::inline, false),
        ("atomic", backends::atomic, false),
        ("separate-relay", backends::ticket, true),
        ("inline-relay", backends::inline, true),
        ("atomic-relay", backends::atomic, true),
    ] {
        let rt = start(1, N).unwrap();
        let local = LocalExecutor::new();
        let mut tasks = Vec::with_capacity(N);
        let mut last = Vec::<AbortHandle>::with_capacity(N);
        let mut extra = Vec::<AbortHandle>::with_capacity(N * (clones - 1));
        for id in 0..N {
            let payload = [id as u8; SIZE];
            let mut task = rt
                .spawn(async move {
                    black_box(&payload);
                    id
                })
                .unwrap();
            let handle = if compact {
                task.compact_abort_handle()
            } else {
                task.abort_handle()
            };
            for _ in 1..clones {
                extra.push(if compact {
                    task.compact_abort_handle()
                } else {
                    handle.clone()
                });
            }
            last.push(handle);
            tasks.push(task);
        }
        for (id, task) in tasks.into_iter().enumerate() {
            assert_eq!(local.run_until(task), Ok(id));
        }
        rt.shutdown();
        let mut sample = Region::new(GLOBAL);
        for right in extra.drain(..) {
            right.abort();
        }
        let partial = sample.change_and_reset();
        for right in last.drain(..) {
            right.abort();
        }
        let final_batch = sample.change();
        assert_eq!(partial.deallocations, 0);
        assert_eq!(partial.allocations + final_batch.allocations, 0);
        assert_eq!(final_batch.deallocations, N);
        println!(
            "{layout},{SIZE},{clones},{N},{},{},{}",
            partial.deallocations, final_batch.deallocations, final_batch.bytes_deallocated
        );
    }
}
