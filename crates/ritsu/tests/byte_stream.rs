//! The same copier bridges a file cursor to TCP and TCP to a file cursor.
use ritsu::{
    files::{Backend, Driver, Policy},
    fs::{AsyncSeek, FileSystem},
    io::{timeout, AsyncRead, AsyncWrite, BufferPool, CopyState, Listener, Stream},
    LocalExecutor,
};
use std::{io, net::Shutdown, path::PathBuf, time::Duration};

async fn copy<R: AsyncRead, W: AsyncWrite>(
    source: &mut R,
    out: &mut W,
    pool: &BufferPool,
) -> io::Result<u64> {
    CopyState::new(pool.acquire().await)?.run(source, out).await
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
            if cfg!(windows) {
                // Positional I/O moves the shared cursor there.
                source.seek(io::SeekFrom::Start(0)).await?;
            }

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
                Ok::<u64, io::Error>(total)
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

#[test]
fn bounded_frames_leave_the_next_byte_on_the_live_socket() -> io::Result<()> {
    use ritsu::io::Transfer;
    struct Collect(Vec<u8>);
    impl AsyncWrite for Collect {
        async fn write<'a>(&'a mut self, buf: &'a [u8]) -> io::Result<usize> {
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
    }

    let ex = LocalExecutor::new();
    ex.run_until(timeout(Duration::from_secs(5), async {
        let listener = Listener::bind(([127, 0, 0, 1], 0).into())?;
        let addr = listener.local_addr()?;
        let client = ex.spawn_local(async move {
            let mut stream = Stream::connect(addr).await?;
            Transfer::new(&b"first:second"[..])
                .write_all(&mut stream)
                .await?;
            // The server cannot wait for EOF or swallow the separator.
            let mut ack = [0u8; 1];
            Transfer::new(&mut ack[..]).read_exact(&mut stream).await?;
            assert_eq!(ack, [1]);
            Ok::<(), io::Error>(())
        });
        let (mut peer, _) = listener.accept().await?;
        let pool = BufferPool::new(1, 64)?;
        let mut copy = CopyState::new(pool.acquire().await)?;
        let mut out = Collect(Vec::new());
        assert_eq!(copy.run_to(&mut peer, &mut out, 5).await?, 5);
        assert_eq!(out.0, b"first");
        let mut separator = [0u8; 1];
        Transfer::new(&mut separator[..])
            .read_exact(&mut peer)
            .await?;
        assert_eq!(separator, [b':']);
        assert_eq!(copy.run_to(&mut peer, &mut out, 11).await?, 11);
        assert_eq!(out.0, b"firstsecond");
        Transfer::new(&[1u8][..]).write_all(&mut peer).await?;
        client.await.unwrap()
    }))
    .expect("frame copy timed out")
}
