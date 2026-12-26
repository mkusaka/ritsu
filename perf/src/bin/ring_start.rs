//! Include the owner join to count allocations after the setup handshake.
#![forbid(unsafe_code)]
#[cfg(not(all(target_os = "linux", feature = "native-files")))]
fn main() {}

#[cfg(all(target_os = "linux", feature = "native-files"))]
fn main() -> std::io::Result<()> {
    use ritsu::{
        uring::{Driver, Staging},
        LocalExecutor,
    };
    use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
    use std::{alloc::System, fs::File, os::unix::fs::FileExt, time::Instant};
    #[global_allocator]
    static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
    let path = std::env::temp_dir().join(format!("ritsu-start-{}", std::process::id()));
    let file = File::create_new(&path)?;
    std::fs::remove_file(path)?;
    file.write_all_at(&[37; 4096], 0)?;
    let local = LocalExecutor::new();
    println!("ring_pair,policy,round,capacity,requests,ns,allocations,reallocations,bytes");
    let mut cases = [
        (1, 0),
        (1, 1),
        (32, 0),
        (32, 1),
        (256, 0),
        (256, 1),
        (32, 32),
    ];
    for round in 0..=32 {
        cases.rotate_left(1);
        for (capacity, count) in cases {
            let mut policies = [("eager", Staging::Eager), ("demand", Staging::OnDemand)];
            if round % 2 == 0 {
                policies.reverse();
            }
            for (policy, staging) in policies {
                let region = Region::new(GLOBAL);
                let start = Instant::now();
                let driver = Driver::with_staging(capacity, None, staging)?;
                if count > 0 {
                    let handle = driver.handle();
                    let mut ops = Vec::with_capacity(count);
                    for _ in 0..count {
                        ops.push(
                            handle
                                .read_at(file.try_clone()?, vec![0; 4096], 0)
                                .map_err(|e| e.error)?,
                        );
                    }
                    for op in ops {
                        let done = local.run_until(op)?;
                        assert_eq!(done.result?, 4096);
                        assert!(done.buffer.iter().all(|&b| b == 37));
                    }
                }
                driver.shutdown()?;
                let ns = start.elapsed().as_nanos();
                let stats = region.change();
                println!(
                    "ring_pair,{policy},{round},{capacity},{count},{ns},{},{},{}",
                    stats.allocations, stats.reallocations, stats.bytes_allocated
                );
            }
        }
    }
    Ok(())
}
