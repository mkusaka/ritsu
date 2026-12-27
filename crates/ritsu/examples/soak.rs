//! Bounded soak across worker admission, file completion and group cancellation.
#[path = "../tests/support/backends.rs"]
mod backends;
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

// Online covariance and variance keep sampling memory constant over long runs.
#[derive(Default)]
struct Trend {
    samples: usize,
    mean_time: f64,
    mean_rss: f64,
    variance: f64,
    covariance: f64,
    first: Option<(Duration, usize)>,
    latest: Option<(Duration, usize)>,
}
impl Trend {
    fn add(&mut self, elapsed: Duration, rss: usize) {
        self.first.get_or_insert((elapsed, rss));
        self.latest = Some((elapsed, rss));
        self.samples += 1;
        let t = elapsed.as_secs_f64();
        let y = rss as f64;
        let dt = t - self.mean_time;
        self.mean_time += dt / self.samples as f64;
        self.mean_rss += (y - self.mean_rss) / self.samples as f64;
        self.variance += dt * (t - self.mean_time);
        self.covariance += dt * (y - self.mean_rss);
    }
    fn rate(&self) -> Option<f64> {
        // Avoid extrapolating a short smoke run or allocator warmup.
        if self.latest?.0 - self.first?.0 < Duration::from_secs(120) {
            return None;
        }
        Some(self.covariance * 3600.0 / self.variance)
    }
}

async fn batch(
    rt: &Runtime,
    driver: &Driver,
    file: &File,
    pool: &ritsu::io::BufferPool,
    round: u64,
) -> io::Result<usize> {
    let mut tasks = rt.group();
    for id in 0..WIDTH {
        let target = file.try_clone()?;
        let io = driver.handle();
        let mut bytes = pool
            .try_acquire()
            .expect("all leases returned between rounds");
        tasks
            .spawn(async move {
                let offset = (id * SIZE) as u64;
                let marker = (round as u8).wrapping_add(id as u8);
                assert!(bytes.iter().all(|b| *b == 0));
                bytes.fill(marker);
                bytes[..8].copy_from_slice(&round.to_le_bytes());
                let address = bytes.as_ptr().addr();
                let write = io
                    .write_pooled(target.try_clone()?, bytes, offset)
                    .unwrap()
                    .await?;
                assert_eq!(write.result?, SIZE);
                assert_eq!(write.buffer.as_ptr().addr(), address);
                bytes = write.buffer;
                bytes.fill(!marker);
                let read = io
                    .read_pooled(target.try_clone()?, bytes, offset)
                    .unwrap()
                    .await?;
                assert_eq!(read.result?, SIZE);
                assert_eq!(read.buffer.as_ptr().addr(), address);
                assert_eq!(&read.buffer[..8], &round.to_le_bytes());
                assert!(read.buffer[8..].iter().all(|b| *b == marker));
                let pending = io.read_pooled(target, read.buffer, offset).unwrap();
                let cancelled = pending.cancel();
                let last = pending.await?;
                assert_eq!(last.buffer.as_ptr().addr(), address);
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
    assert_eq!(pool.available(), WIDTH);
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
    let driver = if let Some(value) = std::env::var_os("RITSU_STALL_MS") {
        #[cfg(all(target_os = "linux", feature = "uring"))]
        {
            let millis = value
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or(io::ErrorKind::InvalidInput)?;
            let ring =
                ritsu::uring::Driver::with_stall_timeout(WIDTH, Duration::from_millis(millis))?;
            println!("stall_ms={millis}");
            Driver::from_native(ring)
        }
        #[cfg(not(all(target_os = "linux", feature = "uring")))]
        {
            let _ = value;
            return Err(io::ErrorKind::Unsupported.into());
        }
    } else {
        Driver::new(policy, WIDTH)?
    };
    let pool = ritsu::io::BufferPool::new(WIDTH, SIZE)?;
    let atomic = std::env::var_os("RITSU_ATOMIC_STEALING").is_some();
    let ticket = std::env::var_os("RITSU_TICKET_STEALING").is_some();
    if atomic && ticket {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let rt = if atomic || ticket {
        #[cfg(target_has_atomic = "64")]
        {
            if atomic {
                println!("scheduler=atomic-stealing");
                backends::atomic(4, WIDTH)?
            } else {
                println!("scheduler=ticket-stealing");
                backends::ticket(4, WIDTH)?
            }
        }
        #[cfg(not(target_has_atomic = "64"))]
        return Err(io::ErrorKind::Unsupported.into());
    } else {
        println!("scheduler=work-stealing");
        Runtime::with_work_stealing(4, WIDTH)?
    };
    let backend = driver.backend();
    let mut peak = 0;
    let mut rss_peak = None;
    let mut trend = Trend::default();
    let mut rounds = 0;
    let mut cancelled = 0;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        cancelled += ex
            .run_until(timeout(
                Duration::from_secs(5),
                batch(&rt, &driver, &file, &pool, rounds),
            ))
            .expect("batch timeout")?;
        rounds += 1;
        if rounds.is_multiple_of(256) {
            if let Some(n) = descriptors() {
                peak = peak.max(n);
            }
            let rss = rss_kib();
            rss_peak = rss_peak.max(rss);
            if let Some(kib) = rss {
                let elapsed = start.elapsed();
                if elapsed >= Duration::from_secs(30) {
                    trend.add(elapsed, kib);
                }
            }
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
    // Worker polling starts a process-wide readiness watchdog. Join it
    // after its clients stop so both samples include the same services.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let stopped = ritsu::io::shutdown_idle_reactor()?;
        println!("reactor_stopped={stopped}");
    }
    let after = descriptors();
    let rss_after = rss_kib();
    if let (Some(a), Some(b)) = (before, after) {
        assert!(b <= a, "descriptor leak {a} -> {b}");
    }
    println!(
        "post_warmup_samples={} rss_kib_per_hour={:?} first_kib={:?} latest_kib={:?}",
        trend.samples,
        trend.rate(),
        trend.first.map(|(_, n)| n),
        trend.latest.map(|(_, n)| n),
    );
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

#[test]
fn rss_slope_excludes_short_windows_and_preserves_sign() {
    let mut trend = Trend::default();
    assert_eq!(trend.rate(), None);
    trend.add(Duration::from_secs(30), 2010);
    trend.add(Duration::from_secs(90), 2008);
    assert_eq!(trend.rate(), None);
    trend.add(Duration::from_secs(150), 2006);
    assert_eq!(trend.rate(), Some(-120.0));
}
