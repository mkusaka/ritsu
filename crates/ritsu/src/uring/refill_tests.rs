use super::*;
use std::io::Write;
use std::os::{fd::OwnedFd, unix::net::UnixStream};
use std::task::Waker;
use std::time::{Duration, Instant};

fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < end, "owner made no progress");
        thread::yield_now();
    }
}

fn read(handle: &Handle) -> (Operation, UnixStream) {
    let (rx, tx) = UnixStream::pair().unwrap();
    let file = File::from(OwnedFd::from(rx));
    (handle.read_at(file, vec![0], 0).unwrap(), tx)
}

fn finish(mut op: Operation) -> Completion {
    let mut out = None;
    until(
        || match Pin::new(&mut op).poll(&mut Context::from_waker(Waker::noop())) {
            std::task::Poll::Ready(value) => {
                out = Some(value.unwrap());
                true
            }
            _ => false,
        },
    );
    out.unwrap()
}

fn beside_slow(full: bool, abandon: bool, shutdown: bool) {
    let driver = match Driver::new(2) {
        Ok(driver) => driver,
        Err(e)
            if matches!(e.raw_os_error(), Some(1 | 13 | 38))
                && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
        {
            return
        }
        Err(e) => panic!("ring setup: {e}"),
    };
    let handle = driver.handle();
    let (slow, mut release) = read(&handle);
    until(|| handle.tx.is_empty());
    // Channel removal proves that the next arrival missed the initial batch.
    // The timeout only bounds a failed run; the assertions check ordering.
    let (signal, wait) = std::sync::mpsc::channel();
    let timer = thread::spawn(move || {
        let released = wait.recv_timeout(Duration::from_secs(1)).is_ok();
        release.write_all(&[7]).unwrap();
        released
    });
    if full {
        let (peer, mut writer) = read(&handle);
        assert_eq!(handle.permits.available_permits(), 0);
        writer.write_all(&[9]).unwrap();
        assert_eq!(finish(peer).result.unwrap(), 1);
    }
    let cached = || {
        handle
            .read_at(File::open("/proc/self/exe").unwrap(), vec![0; 4], 0)
            .unwrap()
    };
    if abandon {
        drop(cached());
        // The old driver can return both permits before this observation.
        until(|| handle.permits.available_permits() > 0);
        let op = cached();
        let won = op.cancel();
        let done = finish(op);
        if won {
            assert_eq!(done.result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        } else {
            assert_eq!(done.result.unwrap(), 4);
        }
    }
    let fast = cached();
    let join = if shutdown {
        Some(thread::spawn(move || driver.shutdown()))
    } else {
        None
    };
    if shutdown {
        until(|| handle.tx.is_closed());
    }
    let done = finish(fast);
    assert_eq!(done.result.unwrap(), 4);
    assert_eq!(done.buffer, b"\x7fELF");
    let _ = signal.send(());
    assert!(timer.join().unwrap(), "cached read waited for slow read");
    let done = finish(slow);
    assert_eq!(done.result.unwrap(), 1);
    assert_eq!(done.buffer, [7]);
    if let Some(join) = join {
        until(|| join.is_finished());
        join.join().unwrap().unwrap();
    }
}

#[test]
fn later_arrival() {
    beside_slow(false, false, false);
}

#[test]
fn first_vacancy() {
    beside_slow(true, false, false);
}

#[test]
fn abandoned_and_cancelled() {
    beside_slow(false, true, false);
}

#[test]
fn closing_with_live_read() {
    beside_slow(false, false, true);
}

// Run this exact test binary directly, not through cargo under strace. This
// probe uses only interfaces available on both sides of the change.
#[test]
#[ignore = "release measurement on an idle Linux host"]
fn refill_measurement() {
    let width: usize = std::env::var("RITSU_REFILL_DEPTH")
        .unwrap()
        .parse()
        .unwrap();
    assert!(matches!(width, 1 | 2 | 32));
    let driver = Driver::new(width).unwrap();
    let local = crate::LocalExecutor::new();
    let file = File::open("/proc/self/exe").unwrap();
    let cached = |buffer| {
        driver
            .read_at(file.try_clone().unwrap(), buffer, 0)
            .unwrap()
    };
    let mut buffers = vec![vec![0; 4096]; width];
    let mut ops = Vec::with_capacity(width);
    let mut wave = || {
        ops.extend(buffers.drain(..).map(cached));
        for op in ops.drain(..) {
            let done = local.run_until(op).unwrap();
            assert_eq!(done.result.unwrap(), 4096);
            assert_eq!(&done.buffer[..4], b"\x7fELF");
            buffers.push(done.buffer);
        }
    };
    let controlled = std::env::var_os("RITSU_REFILL_CONTROL").is_some();
    let barrier = |stage: &str| {
        if controlled {
            println!("refill:{stage}");
            io::stdout().flush().unwrap();
            let mut line = String::new();
            assert_ne!(io::stdin().read_line(&mut line).unwrap(), 0);
        }
    };
    barrier("pin");
    for _ in 0..256 / width {
        wave();
    }
    if width == 2 {
        let (slow, mut release) = read(&driver);
        until(|| driver.tx.is_empty());
        let timer = thread::spawn(move || {
            thread::sleep(Duration::from_secs(1));
            release.write_all(&[7]).unwrap();
        });
        let fd = file.try_clone().unwrap();
        let bytes = vec![0; 4096];
        let start = Instant::now();
        let fast = driver.read_at(fd, bytes, 0).unwrap();
        let done = local.run_until(fast).unwrap();
        let latency = start.elapsed();
        assert_eq!(done.result.unwrap(), 4096);
        timer.join().unwrap();
        assert_eq!(finish(slow).result.unwrap(), 1);
        println!("cached_beside_slow_ns={}", latency.as_nanos());
    } else {
        barrier("start");
        let mut reads = 0;
        let start = Instant::now();
        let elapsed = loop {
            for _ in 0..256 / width {
                wave();
            }
            reads += 256;
            let elapsed = start.elapsed();
            if (controlled && elapsed >= Duration::from_millis(500))
                || (!controlled && reads == 16384)
            {
                break elapsed;
            }
        };
        println!(
            "depth={width} reads={reads} warmup=256 elapsed_ns={}",
            elapsed.as_nanos()
        );
        barrier("stop");
    }
    driver.shutdown().unwrap();
}
