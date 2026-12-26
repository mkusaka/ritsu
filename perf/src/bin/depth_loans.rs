//! Acquire and retire an initialized 4 KiB allocation on every operation.
//! The pool includes checkout, clearing and return. All routes duplicate
//! descriptors, collect in order and verify bytes inside the same executor.
#![forbid(unsafe_code)]
#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use ritsu::{
        files::{Driver, Policy},
        future::buffered,
        io::BufferPool,
        LocalExecutor,
    };
    use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
    use std::{alloc::System, fs::File, num::NonZeroUsize, os::unix::fs::FileExt, time::Instant};
    #[global_allocator]
    static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
    const SIZE: usize = 4096;
    const READS: usize = 4096;
    let path = std::env::temp_dir().join(format!("ritsu-loans-{}", std::process::id()));
    let file = File::create_new(&path)?;
    std::fs::remove_file(path)?;
    for i in 0..32 {
        file.write_all_at(&[1 + i as u8; SIZE], (i * SIZE) as u64)?;
    }
    let local = LocalExecutor::new();
    let rt = tokio::runtime::Builder::new_current_thread().build()?;
    let blocking = Driver::new(Policy::Blocking, 32)?;
    let mut engines = vec!["tokio", "smol", "blocking", "blocking-pool"];
    let native = if std::env::var_os("RITSU_REQUIRE_URING").is_some() {
        engines.extend(["native", "native-pool"]);
        Some(Driver::new(Policy::Native, 32)?)
    } else {
        None
    };
    println!("engine,depth,round,reads,total_ns,wave_p50_ns,wave_p99_ns,allocations,bytes");
    for width in [8, 32] {
        let depth = NonZeroUsize::new(width).unwrap();
        let pool = BufferPool::new(width, SIZE)?;
        for round in 0..=7 {
            engines.rotate_left(1);
            for &engine in &engines {
                let driver = if engine.starts_with("native") {
                    native.as_ref().unwrap()
                } else {
                    &blocking
                };
                let pooled = engine.ends_with("-pool");
                let mut times = Vec::with_capacity(READS / width);
                let region = Region::new(GLOBAL);
                let start = Instant::now();
                local.run_until(async {
                    for _ in 0..READS / width {
                        let wave = Instant::now();
                        let work = (0..width).map(|i| {
                            let fd = file.try_clone().unwrap();
                            let pool = &pool;
                            let rt = &rt;
                            async move {
                                let offset = (i * SIZE) as u64;
                                if pooled {
                                    let bytes = pool.try_acquire().unwrap();
                                    assert_eq!(bytes[i], 0);
                                    let done = driver
                                        .read_pooled(fd, bytes, offset)
                                        .unwrap()
                                        .await
                                        .unwrap();
                                    assert_eq!(done.result.unwrap(), SIZE);
                                    done.buffer[i]
                                } else {
                                    let mut bytes = vec![0; SIZE];
                                    assert_eq!(bytes[i], 0);
                                    if engine == "tokio" || engine == "smol" {
                                        let work = move || {
                                            assert_eq!(
                                                fd.read_at(&mut bytes, offset).unwrap(),
                                                SIZE
                                            );
                                            bytes
                                        };
                                        let result = if engine == "tokio" {
                                            rt.spawn_blocking(work).await.unwrap()
                                        } else {
                                            smol::unblock(work).await
                                        };
                                        result[i]
                                    } else {
                                        let done = driver
                                            .read_at(fd, bytes, offset)
                                            .unwrap()
                                            .await
                                            .unwrap();
                                        assert_eq!(done.result.unwrap(), SIZE);
                                        done.buffer[i]
                                    }
                                }
                            }
                        });
                        let out = buffered(work, depth).await;
                        for (i, v) in out.into_iter().enumerate() {
                            assert_eq!(v, 1 + i as u8);
                        }
                        assert_eq!(pool.available(), width);
                        times.push(wave.elapsed().as_nanos());
                    }
                });
                let total = start.elapsed().as_nanos();
                let stats = region.change();
                times.sort_unstable();
                if round > 0 {
                    println!(
                        "{engine},{width},{round},{READS},{total},{},{},{},{}",
                        times[times.len() / 2],
                        times[times.len() * 99 / 100],
                        stats.allocations,
                        stats.bytes_allocated
                    );
                }
            }
        }
    }
    blocking.shutdown()?;
    if let Some(d) = native {
        d.shutdown()?;
    }
    Ok(())
}
