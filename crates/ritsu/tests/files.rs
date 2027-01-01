use ritsu::{
    files::{Backend, Driver, Policy},
    LocalExecutor,
};
use std::{
    fs::{File, OpenOptions},
    io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn scratch() -> io::Result<(Temp, File)> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = std::env::temp_dir().join(format!(
        "ritsu-files-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&name)?;
    Ok((Temp(name), file))
}
fn conformance(mut driver: Driver) -> io::Result<()> {
    let (temp, file) = scratch()?;
    let ex = LocalExecutor::new();
    let write = driver
        .write_at(file.try_clone()?, b"abc".to_vec(), 1)
        .unwrap();
    if driver.backend() == Backend::Manual {
        assert!(driver.step()?);
    }
    let completed = ex.run_until(write)?;
    assert_eq!(completed.result?, 3);
    assert_eq!(completed.buffer, b"abc");
    let read = driver.read_at(file.try_clone()?, vec![0; 8], 2).unwrap();
    let eof = driver.read_at(file.try_clone()?, vec![1], 4).unwrap();
    let failed = driver.write_at(File::open(&temp.0)?, vec![23], 0).unwrap();
    let handle = driver.handle();
    driver.shutdown()?;
    let done = ex.run_until(read)?;
    assert_eq!(done.result?, 2);
    assert_eq!(&done.buffer[..2], b"bc");
    assert_eq!(ex.run_until(eof)?.result?, 0);
    let done = ex.run_until(failed)?;
    assert!(done.result.is_err());
    assert_eq!(done.buffer, [23]);
    let err = handle.read_at(file, vec![1], 0).err().unwrap();
    assert_eq!(err.error.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(err.buffer, [1]);
    Ok(())
}
#[test]
fn deterministic_conformance() -> io::Result<()> {
    conformance(Driver::new(Policy::Manual, 3)?)
}
#[test]
fn blocking_conformance() -> io::Result<()> {
    conformance(Driver::new(Policy::Blocking, 3)?)
}
#[test]
fn automatic_setup() -> io::Result<()> {
    let driver = Driver::new(Policy::Auto, 3)?;
    #[cfg(not(all(target_os = "linux", feature = "uring")))]
    assert_eq!(driver.backend(), Backend::Blocking);
    if std::env::var_os("RITSU_REQUIRE_URING").is_some()
        && cfg!(all(target_os = "linux", feature = "uring"))
    {
        assert_eq!(driver.backend(), Backend::Native);
    }
    conformance(driver)
}
#[cfg(all(target_os = "linux", feature = "uring"))]
#[test]
fn strict_native_conformance() -> io::Result<()> {
    match Driver::new(Policy::Native, 3) {
        Ok(driver) => {
            assert_eq!(driver.backend(), Backend::Native);
            conformance(driver)?;
            shutdown_with_loan(Driver::new(Policy::Native, 1)?)
        }
        Err(e)
            if matches!(e.raw_os_error(), Some(1 | 13 | 38))
                && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
        {
            Ok(())
        }
        Err(e) => Err(e),
    }
}
#[test]
fn cancelled_write_retains_capacity_without_side_effects() -> io::Result<()> {
    let (_temp, file) = scratch()?;
    let ex = LocalExecutor::new();
    let mut driver = Driver::new(Policy::Manual, 1)?;
    let op = driver.write_at(file.try_clone()?, vec![98], 0).unwrap();
    assert!(op.cancel());
    assert!(!op.cancel());
    let rejected = driver
        .write_at(file.try_clone()?, vec![99], 0)
        .err()
        .unwrap();
    assert_eq!(rejected.error.kind(), io::ErrorKind::WouldBlock);
    assert!(driver.step()?);
    let result = ex.run_until(op)?;
    assert_eq!(
        result.result.unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert_eq!(result.buffer, [98]);
    let retry = driver.write_at(rejected.file, rejected.buffer, 0).unwrap();
    drop(retry);
    assert!(driver.step()?);
    assert!(!driver.step()?);
    assert_eq!(file.metadata()?.len(), 0);
    Ok(())
}
#[test]
fn manual_driver_loss_closes_pending_requests() -> io::Result<()> {
    let (_temp, file) = scratch()?;
    let driver = Driver::new(Policy::Manual, 1)?;
    let handle = driver.handle();
    let rejected = driver.read_at(file, vec![7], u64::MAX).err().unwrap();
    assert_eq!(rejected.error.kind(), io::ErrorKind::InvalidInput);
    let op = handle.read_at(rejected.file, rejected.buffer, 0).unwrap();
    drop(driver);
    assert!(!op.cancel(), "a lost operation is terminal");
    assert_eq!(
        LocalExecutor::new().run_until(op).unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    drop(handle);
    Ok(())
}

#[test]
fn invalid_capacity_cannot_silently_fall_back() {
    for capacity in [0, 257] {
        assert_eq!(
            Driver::new(Policy::Auto, capacity).err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[test]
fn cancelled_buffer_can_be_reused_until_shutdown() -> io::Result<()> {
    let (_temp, file) = scratch()?;
    let ex = LocalExecutor::new();
    let mut driver = Driver::new(Policy::Manual, 1)?;
    let mut bytes = Vec::with_capacity(4096);
    bytes.extend_from_slice(b"reuse");
    let address = bytes.as_ptr();
    let capacity = bytes.capacity();

    for _ in 0..64 {
        let pending = driver.write_at(file.try_clone()?, bytes, 0).unwrap();
        assert!(pending.cancel());
        assert!(driver.step()?);
        let done = ex.run_until(pending)?;
        assert_eq!(done.result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        bytes = done.buffer;
        assert_eq!(bytes.as_ptr(), address);
        assert_eq!(bytes.capacity(), capacity);
        assert_eq!(bytes, b"reuse");
    }

    assert_eq!(file.metadata()?.len(), 0);
    let write = driver.write_at(file.try_clone()?, bytes, 0).unwrap();
    assert!(driver.step()?);
    let done = ex.run_until(write)?;
    assert_eq!(done.result?, 5);
    let mut bytes = done.buffer;
    bytes.fill(0);
    let read = driver.read_at(file, bytes, 2).unwrap();
    driver.shutdown()?;
    let done = ex.run_until(read)?;
    assert_eq!(done.result?, 3);
    assert_eq!(done.buffer.as_ptr(), address);
    assert_eq!(done.buffer.capacity(), capacity);
    assert_eq!(done.buffer, b"use\0\0");
    Ok(())
}

#[test]
fn abandoned_response_releases_single_flight_credit() -> io::Result<()> {
    let (_temp, file) = scratch()?;
    let driver = Driver::new(Policy::Blocking, 1)?;
    let ex = LocalExecutor::new();
    let mut bytes = Vec::with_capacity(2048);
    bytes.extend_from_slice(&[5; 64]);
    let address = bytes.as_ptr();
    let write = driver.write_at(file.try_clone()?, bytes, 0).unwrap();
    let done = ex.run_until(write)?;
    assert_eq!(done.result?, 64);
    assert_eq!(done.buffer.as_ptr(), address);
    let read = driver.read_at(file.try_clone()?, done.buffer, 0).unwrap();
    drop(read);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut target = file;
    let mut empty = Vec::with_capacity(64);
    let original = empty.as_ptr();
    let op = loop {
        match driver.read_at(target, empty, 0) {
            Ok(request) => break request,
            Err(e) => {
                assert_eq!(e.error.kind(), io::ErrorKind::WouldBlock);
                assert!(std::time::Instant::now() < deadline, "credit leaked");
                target = e.file;
                empty = e.buffer;
                std::thread::yield_now();
            }
        }
    };
    driver.shutdown()?;
    let done = ex.run_until(op)?;
    assert_eq!(done.result?, 0);
    assert!(done.buffer.is_empty());
    assert_eq!(done.buffer.as_ptr(), original);
    Ok(())
}

#[test]
fn pooled_round_trip_keeps_the_same_allocation() -> io::Result<()> {
    for policy in [Policy::Manual, Policy::Blocking, Policy::Auto] {
        let mut driver = Driver::new(policy, 1)?;
        if policy == Policy::Auto && std::env::var_os("RITSU_REQUIRE_URING").is_some() {
            assert_eq!(driver.backend(), Backend::Native);
        }
        let ex = LocalExecutor::new();
        let (temp, file) = scratch()?;
        let pool = ritsu::io::BufferPool::new(1, 4)?;
        let mut bytes = pool.try_acquire().unwrap();
        bytes.copy_from_slice(b"data");
        let address = bytes.as_ptr();
        let rejected = driver.read_pooled(file, bytes, u64::MAX).err().unwrap();
        assert_eq!(rejected.error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(address, rejected.buffer.as_ptr());
        let op = driver
            .write_pooled(rejected.file, rejected.buffer, 0)
            .map_err(|e| e.error)?;
        assert!(pool.try_acquire().is_none());
        if policy == Policy::Manual {
            assert!(driver.step()?);
        }
        let mut out = ex.run_until(op)?;
        assert_eq!(out.result?, 4);
        assert_eq!(address, out.buffer.as_ptr());
        out.buffer.fill(0);
        let op = driver
            .read_pooled(File::open(&temp.0)?, out.buffer, 1)
            .map_err(|e| e.error)?;
        if policy == Policy::Manual {
            assert!(driver.step()?);
        }
        let out = ex.run_until(op)?;
        assert_eq!(out.result?, 3);
        assert_eq!(&*out.buffer, b"ata\0");
        assert_eq!(address, out.buffer.as_ptr());
        let op = driver
            .write_pooled(File::open(&temp.0)?, out.buffer, 0)
            .map_err(|e| e.error)?;
        driver.shutdown()?;
        let out = ex.run_until(op)?;
        assert!(out.result.is_err());
        assert_eq!(out.buffer.as_ptr(), address);
        assert_eq!(pool.available(), 0);
        drop(out);
        let recycled = pool.try_acquire().unwrap();
        assert_eq!(address, recycled.as_ptr());
        assert_eq!(&*recycled, &[0; 4]);
    }
    Ok(())
}

// Shutdown can race either side of publication. Keep the request or its
// receipt in the task until the runtime destroys it, not just until wakeup.
fn shutdown_with_loan(mut driver: Driver) -> io::Result<()> {
    use std::{future, future::Future, sync::mpsc, task::Poll, time::Duration};

    let (path, file) = scratch()?;
    let pool = ritsu::io::BufferPool::new(1, 4)?;
    let mut bytes = pool.try_acquire().unwrap();
    bytes.copy_from_slice(b"loan");
    let mut op = Box::pin(driver.write_pooled(file, bytes, 0).map_err(|e| e.error)?);
    let runtime = ritsu::Runtime::new(1, 1)?;
    let (polled, wait) = mpsc::channel();
    let task = runtime
        .spawn(async move {
            let receipt = future::poll_fn(|cx| Poll::Ready(op.as_mut().poll(cx))).await;
            polled.send(()).unwrap();
            future::pending::<()>().await;
            drop((op, receipt));
        })
        .unwrap();
    let limit = Duration::from_secs(30);
    wait.recv_timeout(limit).unwrap();
    assert_eq!(pool.available(), 0);
    runtime.shutdown_timeout(limit).unwrap();
    assert!(LocalExecutor::new()
        .run_until(task)
        .unwrap_err()
        .is_cancelled());
    if driver.backend() == Backend::Manual {
        // Force the late receipt after the task and its executor are gone.
        assert_eq!(pool.available(), 0);
        assert!(driver.step()?);
        assert_eq!(std::fs::metadata(&path.0)?.len(), 0);
    }
    driver.shutdown()?;
    assert_eq!(pool.available(), 1);
    let contents = std::fs::read(&path.0)?;
    assert!(contents.is_empty() || contents == b"loan");
    Ok(())
}

#[test]
fn manual_shutdown_with_loan() -> io::Result<()> {
    shutdown_with_loan(Driver::new(Policy::Manual, 1)?)
}

#[test]
fn blocking_shutdown_with_loan() -> io::Result<()> {
    shutdown_with_loan(Driver::new(Policy::Blocking, 1)?)
}

#[test]
fn abandoned_pool_request_retires_only_on_dispatch() -> io::Result<()> {
    let mut driver = Driver::new(Policy::Manual, 1)?;
    let (path, file) = scratch()?;
    let pool = ritsu::io::BufferPool::new(1, 4)?;
    let op = driver
        .write_pooled(file, pool.try_acquire().unwrap(), 0)
        .map_err(|e| e.error)?;
    drop(op);
    assert!(pool.try_acquire().is_none());
    assert!(driver.step()?);
    assert_eq!(pool.available(), 1);
    assert_eq!(std::fs::metadata(&path.0)?.len(), 0);
    driver.shutdown()
}

#[test]
fn callback_panics_cannot_abort_later_file_receipts() -> io::Result<()> {
    use std::{
        future::Future,
        sync::Arc,
        task::{Context, Wake, Waker},
    };
    struct Fault;
    impl Wake for Fault {
        fn wake(self: Arc<Self>) {
            struct Payload;
            impl Drop for Payload {
                fn drop(&mut self) {
                    panic!("secondary callback fault");
                }
            }
            std::panic::panic_any(Payload)
        }
    }
    let (_temp, file) = scratch()?;
    let ex = LocalExecutor::new();
    for closed in [false, true] {
        let driver = Driver::new(Policy::Manual, 2)?;
        let mut first = Box::pin(driver.read_at(file.try_clone()?, vec![0; 4], 0).unwrap());
        let waker = Waker::from(Arc::new(Fault));
        assert!(first
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        let second = driver.read_at(file.try_clone()?, vec![0; 4], 0).unwrap();
        if closed {
            drop(driver);
            assert_eq!(
                ex.run_until(first).unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            assert_eq!(
                ex.run_until(second).unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
        } else {
            driver.shutdown()?;
            assert_eq!(ex.run_until(first)?.result?, 0);
            assert_eq!(ex.run_until(second)?.result?, 0);
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn direct_io_on_supporting_filesystems() -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let (path, original) = scratch()?;
    drop(original);
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(rustix::fs::OFlags::DIRECT.bits() as i32)
        .open(&path.0)
    {
        Ok(file) => file,
        Err(e)
            if matches!(e.raw_os_error(), Some(22 | 95))
                && std::env::var_os("RITSU_REQUIRE_DIRECT").is_none() =>
        {
            eprintln!("direct I/O unavailable: {e}");
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let driver = Driver::new(Policy::Auto, 1)?;
    if std::env::var_os("RITSU_REQUIRE_URING").is_some() {
        assert_eq!(driver.backend(), Backend::Native);
    }
    let ex = LocalExecutor::new();
    let pool = ritsu::io::BufferPool::new_aligned(1, 4096, 4096)?;
    let mut buf = pool.try_acquire().unwrap();
    let ptr = buf.as_ptr();
    buf.fill(57);
    let mut write = ex.run_until(driver.write_pooled(file.try_clone()?, buf, 0).unwrap())?;
    assert_eq!(write.result?, 4096);
    write.buffer.fill(0);
    let read = ex.run_until(driver.read_pooled(file, write.buffer, 0).unwrap())?;
    assert_eq!(read.result?, 4096);
    assert_eq!(read.buffer.as_ptr(), ptr);
    assert!(read.buffer.iter().all(|&v| v == 57));
    driver.shutdown()
}

#[test]
fn manual_drain_leaves_step_available() -> io::Result<()> {
    let mut driver = Driver::new(Policy::Manual, 1)?;
    let ex = LocalExecutor::new();
    assert_eq!(
        ex.run_until(driver.drain()).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    let (_path, file) = scratch()?;
    let op = driver.write_at(file, vec![4], 0).unwrap();
    assert!(driver.step()?);
    assert_eq!(ex.run_until(op)?.result?, 1);
    driver.shutdown()
}

#[test]
fn premise_file_thread_returns_a_failed_reads_buffer_and_keeps_serving() -> io::Result<()> {
    let (path, file) = scratch()?;
    let write_only = OpenOptions::new().write(true).open(&path.0)?;
    let driver = Driver::new(Policy::Blocking, 1)?;
    let ex = LocalExecutor::new();
    let buffer = vec![7; 8];
    let allocation = buffer.as_ptr();
    let read = driver.read_at(write_only, buffer, 0).unwrap();
    let failed = ex.run_until(read)?;
    assert!(failed.result.is_err());
    assert_eq!(failed.buffer, [7; 8]);
    assert_eq!(failed.buffer.as_ptr(), allocation);
    let write = driver.write_at(file, failed.buffer, 0).unwrap();
    assert_eq!(ex.run_until(write)?.result?, 8);
    driver.shutdown()
}

#[test]
fn repeated_file_drain_closes_all_handles_and_preserves_replies() -> io::Result<()> {
    for policy in [Policy::Blocking, Policy::Auto] {
        let driver = Driver::new(policy, 8)?;
        let handle = driver.handle();
        let (_path, file) = scratch()?;
        let mut ops = Vec::new();
        for n in 0..8 {
            ops.push(
                handle
                    .write_at(file.try_clone()?, vec![n], n as u64)
                    .unwrap(),
            );
        }
        let ex = LocalExecutor::new();
        ex.run_until(driver.drain())?;
        assert_eq!(
            handle
                .write_at(file, vec![8], 8)
                .err()
                .unwrap()
                .error
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        ex.run_until(driver.drain())?;
        driver.shutdown()?;
        for op in ops {
            assert_eq!(ex.run_until(op)?.result?, 1);
        }
    }
    Ok(())
}
