//! The same copier bridges a file cursor to TCP and TCP to a file cursor.
use ritsu::{
    files::{Backend, Driver, Policy},
    fs::FileSystem,
    io::{timeout, AsyncRead, AsyncWrite, BufferPool, Listener, Stream},
    LocalExecutor,
};
use std::{io, net::Shutdown, path::PathBuf, time::Duration};

async fn copy<R: AsyncRead, W: AsyncWrite>(
    source: &mut R,
    out: &mut W,
    pool: &BufferPool,
) -> io::Result<usize> {
    let mut total = 0;
    let mut buffer = pool.acquire().await;
    loop {
        let (count, bytes) = source.read_owned(buffer).await;
        let n = count?;
        if n == 0 {
            return Ok(total);
        }
        let (first, bytes) = out.write_owned(bytes, n).await;
        let mut offset = first?;
        if offset == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        while offset < n {
            let written = out.write(&bytes[offset..n]).await?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            offset += written;
        }
        total += n;
        buffer = bytes;
    }
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn positioned_input_streams_over_loopback_then_round_trips() -> io::Result<()> {
    let strict = std::env::var_os("RITSU_REQUIRE_URING").is_some();
    let driver = Driver::new(if strict { Policy::Native } else { Policy::Auto }, 2)?;
    if strict {
        assert_eq!(driver.backend(), Backend::Native);
    }
    let fs = FileSystem::new(2, 8)?;
    let ex = LocalExecutor::new();
    let temp = Temp(std::env::temp_dir().join(format!("ritsu-stream-{}", std::process::id())));
    let input = temp.0.join("source");
    let output = temp.0.join("dest");
    let result = ex
        .run_until(timeout(Duration::from_secs(10), async {
            fs.create_dir_all(&temp.0).await?;
            let mut source = fs.create(input).await?;
            let original = (0..131_079).map(|x| (x % 251) as u8).collect::<Vec<_>>();
            let address = original.as_ptr();
            let completion = source
                .write_at(&driver.handle(), original, 0)
                .map_err(|e| e.error)?
                .await?;
            assert_eq!(completion.result?, completion.buffer.len());
            assert_eq!(completion.buffer.as_ptr(), address);

            let listener = Listener::bind(([127, 0, 0, 1], 0).into())?;
            let addr = listener.local_addr()?;
            let pool = BufferPool::new(2, 4096)?;
            let service = pool.clone();
            let path = output.clone();
            let server = ex.spawn_local(async move {
                let (mut peer, _) = listener.accept().await?;
                let fs = FileSystem::new(1, 4)?;
                let mut destination = fs.create(path).await?;
                let total = copy(&mut peer, &mut destination, &service).await?;
                destination.close().await?;
                fs.shutdown();
                Ok::<usize, io::Error>(total)
            });
            let mut client = Stream::connect(addr).await?;
            let sent = copy(&mut source, &mut client, &pool).await?;
            client.shutdown(Shutdown::Write)?;
            assert_eq!(server.await.unwrap()?, sent);
            assert_eq!(pool.available(), 2);
            assert_eq!(fs.read(output).await?, completion.buffer);
            source.close().await
        }))
        .expect("copy timed out");
    driver.shutdown()?;
    fs.shutdown();
    result
}
