// Compiled by tests/uring.rs here and tests/threads.rs in ritsu-core-proto, with `ritsu` as a name
// for each.
use ritsu::{
    uring::{Driver, Staging},
    LocalExecutor,
};
use std::{
    fs::{File, OpenOptions},
    io,
};

#[test]
fn invalid_capacity_fails_before_setup() {
    assert_eq!(Staging::default(), Staging::Eager);
    for limit in [0, 257] {
        assert_eq!(
            Driver::with_staging(limit, None, Staging::OnDemand)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            Driver::new(limit).err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

fn temporary_file(tag: &str) -> io::Result<File> {
    let path = std::env::temp_dir().join(format!("ritsu-uring-{tag}-{}", std::process::id()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}

fn driver() -> io::Result<Option<Driver>> {
    let driver = match Driver::new(8) {
        Ok(driver) => driver,
        Err(err)
            if matches!(err.raw_os_error(), Some(1 | 13 | 38))
                && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
        {
            eprintln!(
                "Skipping native io_uring: {err}. Set RITSU_REQUIRE_URING=1 to require setup."
            );
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    Ok(Some(driver))
}

#[test]
fn native_round_trip() -> io::Result<()> {
    let Some(driver) = driver()? else {
        return Ok(());
    };
    let file = temporary_file("roundtrip")?;
    let ex = LocalExecutor::new();
    let first = driver
        .write_at(file.try_clone()?, b"Rust".to_vec(), 0)
        .unwrap();
    let second = driver
        .write_at(file.try_clone()?, b"IO".to_vec(), 4)
        .unwrap();
    for (op, expected) in [(first, b"Rust".as_slice()), (second, b"IO".as_slice())] {
        let done = ex.run_until(op)?;
        assert_eq!(done.result?, expected.len());
        assert_eq!(done.buffer, expected);
    }
    let mut buffer = Vec::with_capacity(32);
    buffer.resize(3, 0);
    let read = driver.read_at(file.try_clone()?, buffer, 1).unwrap();
    let eof = driver.read_at(file.try_clone()?, vec![0; 8], 6).unwrap();
    let bad = driver
        .write_at(File::open("/dev/null")?, vec![42], 0)
        .unwrap();
    let abandon = driver.read_at(file.try_clone()?, vec![0; 6], 0).unwrap();
    drop(abandon);
    let handle = driver.handle();
    driver.shutdown()?;
    let done = ex.run_until(read)?;
    assert_eq!(done.result?, 3);
    assert_eq!(done.buffer, b"ust");
    assert_eq!(ex.run_until(eof)?.result?, 0);
    let failed = ex.run_until(bad)?;
    assert!(failed.result.is_err());
    assert_eq!(failed.buffer, [42]);
    let rejected = handle.read_at(file, vec![8], 0).err().unwrap();
    assert_eq!(rejected.error.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(rejected.buffer, [8]);
    Ok(())
}

// Cross the driver depth many times. Each worker has a unique block, so this
// exercises concurrent producers and offset isolation without write races.
#[test]
fn native_sharded_file() -> io::Result<()> {
    use ritsu::{time::timeout, Runtime};
    use std::{os::unix::fs::FileExt, time::Duration};
    let Some(driver) = driver()? else {
        return Ok(());
    };
    let file = temporary_file("sharded")?;
    let runtime = Runtime::with_work_stealing(4, 16)?;
    let mut group = runtime.group();
    for shard in 0..8u8 {
        let handle = driver.handle();
        let target = file.try_clone()?;
        group
            .spawn(async move {
                let offset = u64::from(shard) * 4096;
                let mut buffer = vec![0; 4096];
                for round in 0..16u8 {
                    let byte = 16 * shard + round;
                    buffer.fill(byte);
                    let written = handle
                        .write_at(target.try_clone()?, buffer, offset)
                        .unwrap()
                        .await?;
                    assert_eq!(written.result?, 4096);
                    buffer = written.buffer;
                    buffer.fill(!byte);
                    let read = handle
                        .read_at(target.try_clone()?, buffer, offset)
                        .unwrap()
                        .await?;
                    assert_eq!(read.result?, 4096);
                    buffer = read.buffer;
                    assert!(buffer.iter().all(|x| *x == byte));
                }
                Ok::<_, io::Error>(())
            })
            .unwrap();
    }
    let results = LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(30), group.join_all()))
        .expect("file jobs timed out");
    for task in results {
        task.expect("worker cancelled")?;
    }
    runtime.shutdown();
    driver.shutdown()?;
    let mut buf = [0u8; 4096];
    for shard in 0..8u8 {
        file.read_exact_at(&mut buf, u64::from(shard) * 4096)?;
        assert_eq!(buf, [16 * shard + 15; 4096]);
    }
    Ok(())
}

#[test]
fn native_shutdown_preserves_buffer_identity_and_cancel_outcome() -> io::Result<()> {
    let Some(driver) = driver()? else {
        return Ok(());
    };
    let file = temporary_file("shutdown")?;
    file.set_len(8)?;
    let survivor = driver.handle();
    let mut pending = Vec::new();
    for offset in 0..8u8 {
        let bytes = vec![offset + 1];
        let address = bytes.as_ptr();
        let op = driver
            .write_at(file.try_clone()?, bytes, offset.into())
            .unwrap();
        let cancelled = offset % 2 == 0 && op.cancel();
        pending.push((op, address, cancelled));
    }
    driver.shutdown()?;
    let ex = LocalExecutor::new();
    let mut expected = vec![0u8; 8];
    for (index, (op, address, cancelled)) in pending.into_iter().enumerate() {
        assert!(!op.cancel());
        let done = ex.run_until(op)?;
        assert_eq!(done.buffer.as_ptr(), address);
        assert_eq!(done.buffer, [index as u8 + 1]);
        if cancelled {
            assert_eq!(done.result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        } else {
            assert_eq!(done.result?, 1);
            expected[index] = index as u8 + 1;
        }
    }
    let rejected = survivor.read_at(file, vec![0; 8], 0).err().unwrap();
    assert_eq!(rejected.error.kind(), io::ErrorKind::BrokenPipe);
    let mut bytes = rejected.buffer;
    std::os::unix::fs::FileExt::read_exact_at(&rejected.file, &mut bytes, 0)?;
    assert_eq!(bytes, expected);
    Ok(())
}

#[test]
fn stall_timeout_validates_before_setup() {
    use std::time::Duration;
    for limit in [
        Duration::ZERO,
        Duration::MAX,
        Duration::from_nanos(i64::MAX as u64 + 1),
    ] {
        assert_eq!(
            Driver::with_staging(1, Some(limit), Staging::OnDemand)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            Driver::with_stall_timeout(1, limit).err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[test]
fn timed_owner_completes_regular_batches() -> io::Result<()> {
    for policy in [Staging::Eager, Staging::OnDemand] {
        let driver = match Driver::with_staging(2, Some(std::time::Duration::from_secs(5)), policy)
        {
            Ok(d) => d,
            Err(e)
                if (matches!(e.raw_os_error(), Some(1 | 13 | 38))
                    || e.kind() == io::ErrorKind::Unsupported)
                    && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
            {
                return Ok(())
            }
            Err(e) => return Err(e),
        };
        let file = temporary_file("timed")?;
        let ex = LocalExecutor::new();
        for i in 0..16 {
            let op = driver
                .write_at(file.try_clone()?, vec![i; 8], 0)
                .map_err(|e| e.error)?;
            assert_eq!(ex.run_until(op)?.result?, 8);
            let op = driver
                .read_at(file.try_clone()?, vec![0; 8], 0)
                .map_err(|e| e.error)?;
            let done = ex.run_until(op)?;
            assert_eq!(done.result?, 8);
            assert_eq!(done.buffer, vec![i; 8]);
        }
        assert!(driver.recovery().snapshot().is_none());
        driver.shutdown()?;
    }
    Ok(())
}

#[test]
fn adopting_timed_ring_keeps_live_requests_and_closes_existing_handles() -> io::Result<()> {
    let ring = match Driver::with_stall_timeout(2, std::time::Duration::from_secs(5)) {
        Ok(d) => d,
        Err(e)
            if (matches!(e.raw_os_error(), Some(1 | 13 | 38))
                || e.kind() == io::ErrorKind::Unsupported)
                && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
        {
            return Ok(())
        }
        Err(e) => return Err(e),
    };
    let file = temporary_file("adopt")?;
    let old = ring.handle();
    let write = old
        .write_at(file.try_clone()?, vec![45; 64], 0)
        .map_err(|e| e.error)?;
    let driver = ritsu::files::Driver::from_native(ring);
    assert_eq!(driver.backend(), ritsu::files::Backend::Native);
    let ex = LocalExecutor::new();
    let bytes = ex.run_until(write)?.buffer;
    let read = driver
        .handle()
        .read_at(file.try_clone()?, vec![0; 64], 0)
        .map_err(|e| e.error)?;
    let output = ex.run_until(read)?;
    assert_eq!(output.result?, 64);
    assert_eq!(output.buffer, bytes);
    let monitor = driver.recovery().unwrap();
    driver.shutdown()?;
    assert!(monitor.snapshot().is_none());
    assert_eq!(
        old.read_at(file, bytes, 0).err().unwrap().error.kind(),
        io::ErrorKind::BrokenPipe
    );
    Ok(())
}

#[test]
fn async_drain_closes_clones_before_join() -> io::Result<()> {
    let Some(driver) = driver()? else {
        return Ok(());
    };
    let handle = driver.handle();
    let file = temporary_file("drain")?;
    let op = handle
        .write_at(file.try_clone()?, vec![41; 8], 0)
        .map_err(|e| e.error)?;
    let ex = LocalExecutor::new();
    ex.run_until(ritsu::time::timeout(
        std::time::Duration::from_secs(5),
        driver.drain(),
    ))
    .unwrap()?;
    assert_eq!(ex.run_until(op)?.result?, 8);
    let rejected = handle.read_at(file, vec![0; 8], 0).err().unwrap();
    assert_eq!(rejected.error.kind(), io::ErrorKind::BrokenPipe);
    ex.run_until(driver.drain())?;
    driver.shutdown()
}

#[test]
fn native_budget_reopens_after_exit_with_monitors_and_handles_alive() -> io::Result<()> {
    use ritsu::uring::RingBudget;
    let budget = RingBudget::new(3);
    let owner = match budget.open(3, None, Staging::OnDemand) {
        Ok(driver) => driver,
        Err(e)
            if matches!(e.raw_os_error(), Some(1 | 13 | 38))
                && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
        {
            assert_eq!(budget.available(), 3);
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let monitor = owner.recovery();
    let handle = owner.handle();
    assert_eq!(budget.available(), 0);
    assert!(
        matches!(budget.open(1, None, Staging::Eager),Err(e) if e.kind()==io::ErrorKind::WouldBlock)
    );
    let write = handle
        .write_at(temporary_file("budget")?, vec![9; 4], 0)
        .unwrap();
    let ex = LocalExecutor::new();
    ex.run_until(owner.drain())?;
    assert_eq!(budget.available(), 3);
    let next = budget.open(3, None, Staging::Eager)?;
    assert_eq!(ex.run_until(write)?.result?, 4);
    assert!(monitor.snapshot().is_none());
    drop(handle);
    owner.shutdown()?;
    assert_eq!(budget.available(), 0);
    next.shutdown()?;
    assert_eq!(budget.available(), 3);
    Ok(())
}
