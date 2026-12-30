use ritsu::{
    files::{Driver, Policy},
    fs::{AsyncSeek, FileSystem},
    io::{AsyncRead, AsyncWrite},
    LocalExecutor,
};
use std::{
    io::{self, SeekFrom},
    path::PathBuf,
};

struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        Self(std::env::temp_dir().join(format!("ritsu-fs-{tag}-{}", std::process::id())))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn tree_round_trip_and_missing_path() -> io::Result<()> {
    let root = Scratch::new("paths");
    let fs = FileSystem::new(2, 4)?;
    let result = LocalExecutor::new().run_until(async {
        fs.create_dir_all(&root.0).await?;
        let a = root.0.join("a");
        let b = root.0.join("b");
        let c = root.0.join("c");
        assert_eq!(
            fs.read(&a).await.unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs.write(&a, b"abc".to_vec()).await?;
        let read_only = fs.open(&a).await?;
        let bytes = b"xyz".to_vec();
        let ptr = bytes.as_ptr();
        let (returned, result) = read_only.write_owned(bytes).await?;
        assert!(result.is_err());
        assert_eq!(returned.as_ptr(), ptr);
        assert_eq!(returned, b"xyz");
        read_only.close().await?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        assert_eq!(
            fs.open_with(&a, options).await.err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs.metadata(&a).await?.len(), 3);
        assert_eq!(fs.copy(&a, &b).await?, 3);
        fs.rename(&a, &c).await?;
        assert_eq!(fs.read(&c).await?, b"abc");
        assert_eq!(fs.read_dir(&root.0).await?.len(), 2);
        fs.remove_file(b).await?;
        fs.remove_file(c).await?;
        fs.remove_dir(&root.0).await?;
        let peers = fs.resolve("localhost", 8080).await?;
        assert!(!peers.is_empty() && peers.iter().all(|p| p.port() == 8080));
        Ok(())
    });
    fs.shutdown();
    result
}

#[test]
fn vectored_and_positioned_io_preserve_cursor() -> io::Result<()> {
    let root = Scratch::new("cursor");
    let fs = FileSystem::new(2, 4)?;
    let mut driver = Driver::new(Policy::Manual, 1)?;
    let result = LocalExecutor::new().run_until(async {
        fs.create_dir_all(&root.0).await?;
        let path = root.0.join("data");
        let mut file = fs.create(&path).await?;
        let n = file
            .write_vectored(vec![b"ab".to_vec(), b"cd".to_vec()])
            .await?;
        file.write_all(b"abcd"[n..].to_vec()).await?;
        assert_eq!(file.write(b"e").await?, 1);
        file.flush().await?;
        file.sync_data().await?;
        assert_eq!(file.seek(SeekFrom::Start(1)).await?, 1);
        let write = file.write_at(&driver.handle(), b"XY".to_vec(), 2).unwrap();
        let err = file
            .read_at(&driver.handle(), vec![42; 3], 0)
            .err()
            .unwrap();
        assert_eq!(err.error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(err.buffer, [42; 3]);
        let pool = ritsu::io::BufferPool::new(1, 2)?;
        let bytes = pool.try_acquire().unwrap();
        let ptr = bytes.as_ptr();
        let rejected = file.read_pooled(&driver.handle(), bytes, 0).err().unwrap();
        assert_eq!(rejected.error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(ptr, rejected.buffer.as_ptr());
        assert!(driver.step()?);
        assert_eq!(write.await?.result?, 2);
        let op = file
            .read_pooled(&driver.handle(), rejected.buffer, 2)
            .unwrap();
        assert!(driver.step()?);
        let out = op.await?;
        assert_eq!(out.result?, 2);
        assert_eq!(&*out.buffer, b"XY");
        let op = file.write_pooled(&driver.handle(), out.buffer, 2).unwrap();
        assert!(driver.step()?);
        let out = op.await?;
        assert_eq!(out.result?, 2);
        assert_eq!(ptr, out.buffer.as_ptr());
        drop(out.buffer);
        assert_eq!(pool.available(), 1);
        assert_eq!(file.seek(SeekFrom::Current(0)).await?, 1);
        let (n, parts) = file.read_vectored(vec![vec![0; 1], vec![0; 3]]).await?;
        assert!(n > 0);
        assert_eq!(parts.concat()[..n], b"bXYe"[..n]);
        file.set_len(4).await?;
        file.sync_all().await?;
        assert_eq!(file.metadata().await?.len(), 4);
        file.close().await?;
        let mut reopened = fs.open(&path).await?;
        let mut buf = [0; 4];
        assert_eq!(reopened.read(&mut buf).await?, 4);
        assert_eq!(buf, *b"abXY");
        assert_eq!(reopened.read(&mut buf).await?, 0);
        assert!(reopened.write(b"x").await.is_err());
        reopened.close().await
    });
    driver.shutdown()?;
    fs.shutdown();
    result
}

#[test]
fn cursor_loan_survives_short_read_eof_and_syscall_error() -> io::Result<()> {
    let root = Scratch::new("loan");
    let fs = FileSystem::new(1, 1)?;
    let result = LocalExecutor::new().run_until(async {
        fs.create_dir_all(&root.0).await?;
        let path = root.0.join("bytes");
        let file = fs.create(&path).await?;
        let bytes = b"abc".to_vec();
        let id = bytes.as_ptr();
        let (bytes, n) = file.write_owned(bytes).await?;
        assert_eq!(n?, 3);
        assert_eq!(id, bytes.as_ptr());
        file.close().await?;
        let file = fs.open(&path).await?;
        let buf = vec![9; 8];
        let id = buf.as_ptr();
        let (buf, n) = file.read_owned(buf).await?;
        assert_eq!(n?, 3);
        assert_eq!(&buf[..3], b"abc");
        assert_eq!(&buf[3..], &[9; 5]);
        let (buf, n) = file.read_owned(buf).await?;
        assert_eq!(n?, 0);
        let (buf, n) = file.write_owned(buf).await?;
        assert!(n.is_err());
        assert_eq!(buf.as_ptr(), id);
        file.close().await
    });
    fs.shutdown();
    result
}

#[test]
fn independent_loans_outlive_cursor_close() -> io::Result<()> {
    let root = Scratch::new("duplicates");
    let fs = FileSystem::new(1, 4)?;
    let mut driver = Driver::new(Policy::Manual, 2)?;
    let result = LocalExecutor::new().run_until(async {
        fs.create_dir_all(&root.0).await?;
        let file = fs.create(root.0.join("bytes")).await?;
        file.write_all(b"abcd".to_vec()).await?;
        let pool = ritsu::io::BufferPool::new(2, 2)?;
        let a = pool.try_acquire().unwrap();
        let b = pool.try_acquire().unwrap();
        let ids = [a.as_ptr(), b.as_ptr()];
        let first = file.read_pooled(&driver.handle(), a, 2).unwrap();
        let second = file.read_pooled(&driver.handle(), b, 0).unwrap();
        file.close().await?;
        assert_eq!(pool.available(), 0);
        assert!(driver.step()?);
        assert!(driver.step()?);
        let y = second.await?;
        let ny = y.result?;
        assert!((1..=2).contains(&ny));
        assert_eq!(y.buffer.as_ptr(), ids[1]);
        assert_eq!(&y.buffer[..ny], &b"ab"[..ny]);
        drop(y.buffer);
        assert_eq!(pool.available(), 1);
        let x = first.await?;
        let nx = x.result?;
        assert!((1..=2).contains(&nx));
        assert_eq!(x.buffer.as_ptr(), ids[0]);
        assert_eq!(&x.buffer[..nx], &b"cd"[..nx]);
        drop(x.buffer);
        assert_eq!(pool.available(), 2);
        Ok(())
    });
    fs.shutdown();
    driver.shutdown()?;
    result
}

#[test]
fn a_full_queue_delays_operations_instead_of_failing_them() -> io::Result<()> {
    use std::{
        future::{poll_fn, Future},
        task::Poll,
        time::Duration,
    };
    let root = Scratch::new("full");
    let fs = FileSystem::new(1, 1)?;
    LocalExecutor::new()
        .run_until(ritsu::time::timeout(Duration::from_secs(30), async {
            fs.create_dir_all(&root.0).await?;
            let mut pending: Vec<_> = (0..50)
                .map(|n| {
                    let (fs, path) = (&fs, root.0.join(n.to_string()));
                    Box::pin(async move {
                        let file = fs.create(&path).await?;
                        file.write_all(vec![n; 3]).await?;
                        file.close().await?;
                        assert_eq!(fs.read(&path).await?, [n; 3]);
                        Ok::<_, io::Error>(())
                    })
                })
                .collect();
            let mut failure = None;
            poll_fn(|cx| {
                pending.retain_mut(|job| match job.as_mut().poll(cx) {
                    Poll::Pending => true,
                    Poll::Ready(result) => {
                        failure = failure.take().or(result.err());
                        false
                    }
                });
                if pending.is_empty() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
            failure.map_or(Ok(()), Err)
        }))
        .expect("operations stopped making progress")?;
    fs.shutdown();
    Ok(())
}

#[test]
fn a_drained_service_reports_broken_pipe() -> io::Result<()> {
    use std::{
        future::Future,
        task::{Context, Waker},
    };
    let fs = FileSystem::new(1, 1)?;
    let ex = LocalExecutor::new();
    let mut cx = Context::from_waker(Waker::noop());
    let file = ex.run_until(fs.open("Cargo.toml"))?;
    ex.run_until(fs.drain())?;
    let mut close = Box::pin(file.close());
    let _ = close.as_mut().poll(&mut cx);
    drop(close);
    assert_eq!(
        ex.run_until(fs.read("Cargo.toml")).unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    fs.shutdown();
    Ok(())
}

#[test]
fn concurrent_positional_reads_do_not_move_the_cursor() -> io::Result<()> {
    let root = Scratch::new("race");
    let fs = FileSystem::new(1, 4)?;
    let driver = Driver::new(Policy::Blocking, 2)?;
    let result = LocalExecutor::new().run_until(async {
        fs.create_dir_all(&root.0).await?;
        let path = root.0.join("bytes");
        let expected: Vec<u8> = (0..=255).cycle().take(4096).collect();
        fs.write(&path, expected.clone()).await?;
        let mut file = fs.open(&path).await?;
        let mut seen = Vec::new();
        let mut buffer = [0; 16];
        loop {
            let other = file
                .read_at(&driver.handle(), vec![0; 64], 1024)
                .map_err(|rejected| rejected.error)?;
            let count = file.read(&mut buffer).await?;
            assert_eq!(other.await?.result?, 64);
            if count == 0 {
                break;
            }
            seen.extend_from_slice(&buffer[..count]);
        }
        assert_eq!(seen, expected);
        file.close().await
    });
    driver.shutdown()?;
    fs.shutdown();
    result
}

#[test]
fn vectored_cursor_returns_allocations_on_eof_and_error() -> io::Result<()> {
    let root = Scratch::new("vectored-owned");
    let fs = FileSystem::new(1, 2)?;
    let result = LocalExecutor::new().run_until(async {
        fs.create_dir_all(&root.0).await?;
        let path = root.0.join("data");
        let file = fs.create(&path).await?;
        let parts = vec![Vec::new(), vec![42], Vec::new()];
        let address = parts[1].as_ptr();
        let (parts, written) = file.write_vectored_owned(parts).await?;
        assert_eq!(written?, 1);
        assert_eq!(parts[1].as_ptr(), address);
        file.close().await?;

        let file = fs.open(&path).await?;
        let (mut parts, denied) = file.write_vectored_owned(parts).await?;
        assert!(denied.is_err());
        assert_eq!(parts[1].as_ptr(), address);
        parts[1][0] = 0;
        parts.push(vec![0x55; 5]);
        let (parts, read) = file.read_vectored_owned(parts).await?;
        assert_eq!(read?, 1);
        assert_eq!(parts[1], [42]);
        let (parts, eof) = file.read_vectored_owned(parts).await?;
        assert_eq!(eof?, 0);
        assert_eq!(parts[1].as_ptr(), address);
        assert_eq!(parts, [vec![], vec![42], vec![], vec![0x55; 5]]);
        file.close().await
    });
    fs.shutdown();
    result
}
