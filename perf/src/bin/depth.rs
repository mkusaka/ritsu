//! Same ordered collector for every backend. Each wave owns N buffers
//! and issues N cached reads before collecting the next wave.
#![forbid(unsafe_code)]
#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use ritsu::{
        files::{Driver, Policy},
        future::buffered,
        LocalExecutor,
    };
    use std::{fs::File, num::NonZeroUsize, os::unix::fs::FileExt, time::Instant};
    const SIZE: usize = 4096;
    const READS: usize = 4096;
    let path = std::env::temp_dir().join(format!("ritsu-depth-{}", std::process::id()));
    let file = File::create_new(&path)?;
    std::fs::remove_file(&path)?;
    for id in 0..32 {
        file.write_all_at(&[id as u8; SIZE], (id * SIZE) as u64)?;
    }
    let local = LocalExecutor::new();
    let tokio = tokio::runtime::Builder::new_current_thread().build()?;
    let blocking = Driver::new(Policy::Blocking, 32)?;
    let native = if std::env::var_os("RITSU_REQUIRE_URING").is_some() {
        Some(Driver::new(Policy::Native, 32)?)
    } else {
        None
    };
    let mut engines = vec!["tokio", "smol", "ritsu-blocking"];
    if native.is_some() {
        engines.push("ritsu-native");
    }
    println!("engine,depth,round,reads,total_ns,wave_p50_ns,wave_p99_ns");
    for width in [8, 32] {
        let depth = NonZeroUsize::new(width).unwrap();
        for round in 0..=7 {
            engines.rotate_left(1);
            for &engine in &engines {
                let mut buffers = vec![vec![0; SIZE]; width];
                let mut times = Vec::with_capacity(READS / width);
                let driver = if engine == "ritsu-native" {
                    native.as_ref().unwrap()
                } else {
                    &blocking
                };
                let began = Instant::now();
                let run = async {
                    for _ in 0..READS / width {
                        let wave = Instant::now();
                        let work = buffers.drain(..).enumerate().map(|(i, mut bytes)| {
                            let fd = file.try_clone().unwrap();
                            let offset = (i * SIZE) as u64;
                            bytes[i] = 255;
                            async move {
                                if engine.starts_with("ritsu") {
                                    let done =
                                        driver.read_at(fd, bytes, offset).unwrap().await.unwrap();
                                    assert_eq!(done.result.unwrap(), SIZE);
                                    done.buffer
                                } else {
                                    let op = move || {
                                        assert_eq!(fd.read_at(&mut bytes, offset).unwrap(), SIZE);
                                        bytes
                                    };
                                    if engine == "tokio" {
                                        tokio::task::spawn_blocking(op).await.unwrap()
                                    } else {
                                        smol::unblock(op).await
                                    }
                                }
                            }
                        });
                        let out = buffered(work, depth).await;
                        times.push(wave.elapsed().as_nanos());
                        for (i, bytes) in out.iter().enumerate() {
                            assert_eq!(bytes[i], i as u8);
                        }
                        buffers = out;
                    }
                };
                match engine {
                    "tokio" => tokio.block_on(run),
                    "smol" => smol::block_on(run),
                    _ => local.run_until(run),
                }
                let elapsed = began.elapsed().as_nanos();
                times.sort_unstable();
                if round > 0 {
                    println!(
                        "{engine},{width},{round},{READS},{elapsed},{},{}",
                        times[times.len() / 2],
                        times[times.len() * 99 / 100]
                    );
                }
            }
        }
    }
    blocking.shutdown()?;
    if let Some(driver) = native {
        driver.shutdown()?;
    }
    Ok(())
}
