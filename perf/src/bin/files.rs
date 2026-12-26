//! Cached 4 KiB pread with a reused owner, one request in flight.
#![forbid(unsafe_code)]

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use ritsu::{
        files::{Driver, Policy},
        io::BufferPool,
        LocalExecutor,
    };
    use std::{fs::File, os::unix::fs::FileExt, time::Instant};
    const N: usize = 1024;
    const SIZE: usize = 4096;
    let path = std::env::temp_dir().join(format!("ritsu-compare-{}", std::process::id()));
    let file = File::create_new(&path)?;
    std::fs::remove_file(&path)?;
    file.write_all_at(&[17; SIZE], 0)?;
    let blocking = Driver::new(Policy::Blocking, 1)?;
    let native = if std::env::var_os("RITSU_REQUIRE_URING").is_some() {
        Some(Driver::new(Policy::Native, 1)?)
    } else {
        None
    };
    let local = LocalExecutor::new();
    let tokio = tokio::runtime::Builder::new_current_thread().build()?;
    let mut engines = vec!["ritsu-blocking", "ritsu-blocking-pool", "tokio", "smol"];
    if native.is_some() {
        engines.extend(["ritsu-native", "ritsu-native-pool"]);
    }
    println!("engine,round,samples,p50_ns,p95_ns,p99_ns,total_ns");
    for round in 0..=7 {
        engines.rotate_left(1);
        for &engine in &engines {
            let mut times = Vec::with_capacity(N);
            let driver = if engine.contains("native") {
                native.as_ref().unwrap()
            } else {
                &blocking
            };
            let pool = BufferPool::new(1, SIZE)?;
            let mut loan = pool.try_acquire().unwrap();
            let mut buf = vec![0; SIZE];
            // Every engine clones the same descriptor, retires the duplicate
            // on its worker and returns the initialized allocation to the caller.
            let start = Instant::now();
            match engine {
                "tokio" | "smol" => {
                    let run = async {
                        for i in 0..N {
                            let start = Instant::now();
                            let fd = file.try_clone()?;
                            let work = move || {
                                let n = fd.read_at(&mut buf, 0);
                                (n, buf)
                            };
                            let (n, out) = if engine == "tokio" {
                                tokio::task::spawn_blocking(work).await.unwrap()
                            } else {
                                smol::unblock(work).await
                            };
                            buf = out;
                            times.push(start.elapsed().as_nanos());
                            assert_eq!((n?, buf[i % SIZE]), (SIZE, 17));
                        }
                        Ok::<(), std::io::Error>(())
                    };
                    if engine == "tokio" {
                        tokio.block_on(run)?
                    } else {
                        smol::block_on(run)?
                    }
                }
                _ => local.run_until(async {
                    for i in 0..N {
                        let start = Instant::now();
                        let fd = file.try_clone()?;
                        let (n, byte) = if engine.ends_with("pool") {
                            let out = driver.read_pooled(fd, loan, 0).unwrap().await?;
                            loan = out.buffer;
                            (out.result?, loan[i % SIZE])
                        } else {
                            let out = driver.read_at(fd, buf, 0).unwrap().await?;
                            buf = out.buffer;
                            (out.result?, buf[i % SIZE])
                        };
                        times.push(start.elapsed().as_nanos());
                        assert_eq!((n, byte), (SIZE, 17));
                    }
                    Ok::<(), std::io::Error>(())
                })?,
            }
            let total = start.elapsed().as_nanos();
            times.sort_unstable();
            if round > 0 {
                println!(
                    "{engine},{round},{N},{},{},{},{total}",
                    times[N / 2],
                    times[N * 95 / 100],
                    times[N * 99 / 100]
                );
            }
        }
    }
    blocking.shutdown()?;
    if let Some(driver) = native {
        driver.shutdown()?;
    }
    Ok(())
}
