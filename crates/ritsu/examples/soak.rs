//! Bounded soak across worker admission, file completion and group cancellation.
use ritsu::{
    files::{Driver, Policy},
    io::{sleep, timeout},
    LocalExecutor, Runtime,
};
use std::{
    fs::{File, OpenOptions},
    io,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const WIDTH: usize = 8;
const SIZE: usize = 4096;
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn descriptors() -> Option<usize> {
    std::fs::read_dir("/proc/self/fd")
        .ok()
        .map(|dir| dir.count())
}

fn rss_kib() -> Option<usize> {
    let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    rollup.lines().find_map(|line| {
        line.strip_prefix("Rss:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}

async fn batch(rt: &Runtime, driver: &Driver, file: &File, round: u64) -> io::Result<usize> {
    let mut tasks = rt.group();
    for id in 0..WIDTH {
        let target = file.try_clone()?;
        let io = driver.handle();
        tasks
            .spawn(async move {
                let offset = (id * SIZE) as u64;
                let marker = (round as u8).wrapping_add(id as u8);
                let mut bytes = vec![marker; SIZE];
                bytes[..8].copy_from_slice(&round.to_le_bytes());
                let write = io
                    .write_at(target.try_clone()?, bytes, offset)
                    .unwrap()
                    .await?;
                assert_eq!(write.result?, SIZE);
                bytes = write.buffer;
                bytes.fill(!marker);
                let read = io
                    .read_at(target.try_clone()?, bytes, offset)
                    .unwrap()
                    .await?;
                assert_eq!(read.result?, SIZE);
                assert_eq!(&read.buffer[..8], &round.to_le_bytes());
                assert!(read.buffer[8..].iter().all(|b| *b == marker));
                let pending = io.read_at(target, read.buffer, offset).unwrap();
                let cancelled = pending.cancel();
                let last = pending.await?;
                if cancelled {
                    assert_eq!(last.result.unwrap_err().kind(), io::ErrorKind::Interrupted);
                } else {
                    assert_eq!(last.result?, SIZE);
                }
                Ok::<_, io::Error>(usize::from(cancelled))
            })
            .unwrap();
    }
    let mut cancelled = 0;
    for task in tasks.join_all().await {
        cancelled += task.unwrap()?;
    }
    let mut pending = rt.group();
    let token = Arc::new(());
    let probe = Arc::downgrade(&token);
    for _ in 0..WIDTH {
        let owned = token.clone();
        pending
            .spawn(async move {
                let _keep = owned;
                std::future::pending::<()>().await
            })
            .unwrap();
    }
    drop(token);
    pending.abort_all();
    for result in pending.join_all().await {
        assert!(result.is_err());
    }
    assert!(probe.upgrade().is_none());
    Ok(cancelled)
}

fn main() -> io::Result<()> {
    let secs =
        std::env::var("RITSU_SOAK_SECONDS").map_or(60, |s| s.parse::<u64>().expect("seconds"));
    assert!(secs > 0);
    let path = std::env::temp_dir().join(format!("ritsu-soak-{}", std::process::id()));
    let file = OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&path)?;
    let temp = Temp(path);
    let ex = LocalExecutor::new();
    ex.run_until(sleep(Duration::from_millis(1)));
    let before = descriptors();
    let rss_before = rss_kib();
    let policy = if std::env::var_os("RITSU_REQUIRE_URING").is_some() {
        Policy::Native
    } else {
        Policy::Auto
    };
    let driver = Driver::new(policy, WIDTH)?;
    let rt = Runtime::with_work_stealing(4, WIDTH)?;
    let backend = driver.backend();
    let mut peak = 0;
    let mut rss_peak = None;
    let mut rounds = 0;
    let mut cancelled = 0;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        cancelled += ex
            .run_until(timeout(
                Duration::from_secs(5),
                batch(&rt, &driver, &file, rounds),
            ))
            .expect("batch timeout")?;
        rounds += 1;
        if rounds.is_multiple_of(256) {
            if let Some(n) = descriptors() {
                peak = peak.max(n);
            }
            let rss = rss_kib();
            rss_peak = rss_peak.max(rss);
            println!(
                "ms={} rounds={rounds} file_cancel={cancelled} sampled_peak_fd={peak} rss_kib={rss:?}",
                start.elapsed().as_millis()
            );
        }
        ex.run_until(sleep(Duration::from_millis(3)));
    }
    rt.shutdown();
    driver.shutdown()?;
    assert_eq!(file.metadata()?.len(), (WIDTH * SIZE) as u64);
    let after = descriptors();
    let rss_after = rss_kib();
    if let (Some(a), Some(b)) = (before, after) {
        assert!(b <= a, "descriptor leak {a} -> {b}");
    }
    drop(file);
    drop(temp);
    let clients = rounds * WIDTH as u64;
    println!(
        "backend={backend:?} ms={} rounds={rounds} jobs={} files={} \
         cancelled_files={cancelled} aborted_jobs={clients} fd_before={before:?} \
         fd_after={after:?} sampled_peak_fd={peak} rss_before_kib={rss_before:?} \
         rss_after_kib={rss_after:?} sampled_peak_rss_kib={rss_peak:?}",
        start.elapsed().as_millis(),
        clients * 2,
        clients * 3,
    );
    Ok(())
}
