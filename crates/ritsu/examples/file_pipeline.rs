//! Bounded file workload. RITSU_FILE_ROUNDS controls the soak duration.
use ritsu::{
    files::{Driver, Policy},
    LocalExecutor, Runtime,
};
use std::{fs::OpenOptions, io, path::PathBuf, time::Instant};

const TASKS: usize = 8;
const BLOCK: usize = 4096;

struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn main() -> io::Result<()> {
    let rounds = std::env::var("RITSU_FILE_ROUNDS").map_or(64, |s| {
        s.parse::<u32>().expect("expected a positive round count")
    });
    assert!(rounds > 0);
    let path = std::env::temp_dir().join(format!("ritsu-pipeline-{}", std::process::id()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    let cleanup = Cleanup(path);
    let driver = Driver::new(Policy::Auto, TASKS)?;
    let backend = driver.backend();
    let rt = Runtime::with_work_stealing(4, TASKS)?;
    let mut group = rt.group();
    let start = Instant::now();
    for id in 0..TASKS {
        let submit = driver.handle();
        let file = file.try_clone()?;
        group
            .spawn(async move {
                let mut buffer = vec![0u8; BLOCK];
                let offset = (id * BLOCK) as u64;
                for round in 0..rounds {
                    let marker = [id as u32, round];
                    for (i, bytes) in buffer.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        bytes.copy_from_slice(&marker[i % 2].to_le_bytes());
                    }
                    let receipt = submit
                        .write_at(file.try_clone()?, buffer, offset)
                        .map_err(|r| r.error)?
                        .await?;
                    if receipt.result? != BLOCK {
                        return Err(io::ErrorKind::WriteZero.into());
                    }
                    buffer = receipt.buffer;
                    buffer.fill(0xff);
                    let receipt = submit
                        .read_at(file.try_clone()?, buffer, offset)
                        .map_err(|r| r.error)?
                        .await?;
                    if receipt.result? != BLOCK {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    buffer = receipt.buffer;
                    for (i, bytes) in buffer.as_chunks::<4>().0.iter().enumerate() {
                        assert_eq!(*bytes, marker[i % 2].to_le_bytes());
                    }
                }
                Ok::<_, io::Error>(())
            })
            .unwrap();
    }
    let results = LocalExecutor::new().run_until(group.join_all());
    rt.shutdown();
    driver.shutdown()?;
    for result in results {
        result.map_err(|_| io::ErrorKind::Interrupted)??;
    }
    assert_eq!(file.metadata()?.len(), (TASKS * BLOCK) as u64);
    drop(file);
    drop(cleanup);
    println!(
        "backend={backend:?}, tasks={TASKS}, operations={}, elapsed_ms={}",
        TASKS as u64 * 2 * rounds as u64,
        start.elapsed().as_millis()
    );
    Ok(())
}
