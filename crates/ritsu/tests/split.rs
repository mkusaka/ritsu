#![cfg(unix)]
use ritsu::{
    io::{
        AsyncRead, AsyncWrite, BufReader, BufferPool, CopyState, PollRead, PollState, PollWrite,
        TcpListener, TcpStream, UnixStream,
    },
    time::timeout,
    LocalExecutor, Runtime,
};
use std::{
    future::{poll_fn, Future},
    io::{ErrorKind, IoSlice, IoSliceMut},
    time::{Duration, Instant},
};
const LIMIT: Duration = Duration::from_secs(20);

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("test timed out")
}
async fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    (client, listener.accept().await.unwrap().0)
}

#[test]
fn owned_halves_run_on_separate_tasks_and_drop_sends_eof() {
    const TOTAL: usize = 1 << 20;
    let runtime = Runtime::new(2, 8).unwrap();
    let ex = LocalExecutor::new();
    ex.run_until(timeout(LIMIT, async {
        let (client, server) = tcp_pair().await;
        let (mut read, mut write) = client.into_split();
        let (mut peer_read, mut peer_write) = server.into_split();
        // The echo and both client directions all make progress at once.
        let echo = runtime
            .spawn(async move {
                let pool = BufferPool::new(1, 4096).unwrap();
                let mut copy = CopyState::new(pool.acquire().await).unwrap();
                copy.run(&mut peer_read, &mut peer_write).await.unwrap()
            })
            .unwrap();
        let sender = runtime
            .spawn(async move { write.write_all(&vec![3; TOTAL]).await.unwrap() })
            .unwrap();
        let mut bytes = vec![0; TOTAL];
        read.read_exact(&mut bytes).await.unwrap();
        assert!(bytes.iter().all(|&b| b == 3));
        sender.await.unwrap();
        // Both writers are gone, so each direction ended with EOF.
        assert_eq!(echo.await.unwrap(), TOTAL as u64);
        assert_eq!(read.read(&mut bytes).await.unwrap(), 0);
    }))
    .unwrap();
}

#[test]
fn reunite_and_forget_keep_writes_open() {
    within(async {
        let (a, mut b) = UnixStream::pair().unwrap();
        let (other, _peer) = UnixStream::pair().unwrap();
        let (read, write) = a.into_split();
        let (other_read, other_write) = other.into_split();
        let error = read.reunite(other_write).unwrap_err();
        assert_eq!(error.to_string(), "halves belong to different streams");
        let read = error.0;
        let mut other = other_read.reunite(error.1).unwrap();
        other.write_all(b"still open").await.unwrap();
        let a = write.reunite(read).unwrap();
        let (mut read, write) = a.into_split();
        write.forget();
        // No EOF was sent. A pending read does not finish.
        let mut byte = [0];
        assert!(timeout(Duration::from_millis(10), b.read(&mut byte))
            .await
            .is_err());
        b.write_all(b"r").await.unwrap();
        read.read_exact(&mut byte).await.unwrap();
        assert_eq!(&byte, b"r");
        drop(read);
        assert_eq!(b.read(&mut byte).await.unwrap(), 0);
    });
}

#[test]
fn cancelled_writer_task_sends_eof_and_peer_close_is_harmless() {
    let ex = LocalExecutor::new();
    let (a, mut b) = UnixStream::pair().unwrap();
    let (mut read, mut write) = a.into_split();
    let writer = ex.spawn_local(async move {
        write.write_all(b"w").await.unwrap();
        std::future::pending::<()>().await;
        drop(write);
    });
    ex.run_until(timeout(LIMIT, async {
        let mut byte = [0];
        b.read_exact(&mut byte).await.unwrap();
        drop(writer);
        assert_eq!(b.read(&mut byte).await.unwrap(), 0);
        drop(b);
        assert_eq!(read.read(&mut byte).await.unwrap(), 0);
    }))
    .unwrap();
    // Shutdown after a full disconnect is not an error.
    let (a, b) = UnixStream::pair().unwrap();
    let (read, write) = a.into_split();
    drop(b);
    write.shutdown().unwrap();
    drop((read, write));
}

#[test]
fn borrowed_halves_transfer_concurrently_and_return_the_stream() {
    async fn relay<R: AsyncRead, W: AsyncWrite>(mut read: R, mut write: W) {
        let mut bytes = [0; 4];
        assert_eq!(read.read(&mut bytes).await.unwrap(), 4);
        assert_eq!(write.write(&bytes).await.unwrap(), 4);
    }
    within(async {
        let (mut a, mut b) = tcp_pair().await;
        a.write_all(b"ping").await.unwrap();
        let (read, write) = b.split();
        relay(read, write).await;
        let (mut read, mut write) = a.split();
        let (mut head, mut tail) = ([0; 1], [0; 3]);
        let mut parts = [IoSliceMut::new(&mut head), IoSliceMut::new(&mut tail)];
        assert_eq!(read.read_vectored(&mut parts).await.unwrap(), 4);
        assert_eq!((&head, &tail), (b"p", b"ing"));
        let parts = [IoSlice::new(b"o"), IoSlice::new(b"k")];
        assert_eq!(write.write_vectored(&parts).await.unwrap(), 2);
        assert_eq!(
            read.as_ref().peer_addr().unwrap().ip().to_string(),
            "127.0.0.1"
        );
        drop((read, write));
        // Borrowed halves never shut the stream down.
        a.write_all(b"!").await.unwrap();
        let mut bytes = [0; 3];
        b.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"ok!");
    });
}

#[test]
fn reunited_stream_supports_bounded_close() {
    within(async {
        let (a, mut b) = tcp_pair().await;
        let (read, write) = a.into_split();
        b.write_all(b"tail").await.unwrap();
        drop(b);
        let a = read.reunite(write).unwrap();
        let discarded = a.close_gracefully(4, Instant::now() + LIMIT).await;
        assert_eq!(discarded.unwrap(), 4);
    });
}

#[test]
fn poll_traits_drive_streams_and_halves() {
    async fn exchange(read: &mut impl PollRead, write: &mut impl PollWrite) {
        let (mut input, mut output) = (PollState::new(), PollState::new());
        let mut bytes = [0; 8];
        let early = poll_fn(|cx| {
            std::task::Poll::Ready(read.poll_read(&mut input, cx, &mut bytes).is_pending())
        });
        assert!(early.await);
        let slices = [IoSlice::new(b"a"), IoSlice::new(b"b")];
        let n = poll_fn(|cx| write.poll_write_vectored(&mut output, cx, &slices)).await;
        assert_eq!(n.unwrap(), 2);
        let n = poll_fn(|cx| read.poll_read(&mut input, cx, &mut bytes)).await;
        assert_eq!(&bytes[..n.unwrap()], b"ab");
        poll_fn(|cx| write.poll_flush(&mut output, cx))
            .await
            .unwrap();
        poll_fn(|cx| write.poll_close_write(&mut output, cx))
            .await
            .unwrap();
        let n = poll_fn(|cx| read.poll_read(&mut input, cx, &mut bytes)).await;
        assert_eq!(n.unwrap(), 0);
        let error = poll_fn(|cx| write.poll_write(&mut output, cx, b"late")).await;
        assert_eq!(error.unwrap_err().kind(), ErrorKind::BrokenPipe);
    }
    within(async {
        let (mut a, mut b) = UnixStream::pair().unwrap();
        exchange(&mut a, &mut b).await;
        let (a, b) = UnixStream::pair().unwrap();
        let (mut read, _keep) = a.into_split();
        let (_open, mut write) = b.into_split();
        exchange(&mut read, &mut write).await;
    });
}

#[test]
fn close_write_reaches_every_stream_and_wrapper() {
    // The reader drains earlier data before EOF. Repeating the call is safe.
    async fn finish(mut write: impl AsyncWrite, mut read: impl AsyncRead) {
        assert_eq!(write.write(b"end").await.unwrap(), 3);
        write.flush().await.unwrap();
        write.close_write().await.unwrap();
        write.close_write().await.unwrap();
        let mut bytes = [0; 8];
        assert_eq!(read.read(&mut bytes).await.unwrap(), 3);
        assert_eq!(read.read(&mut bytes).await.unwrap(), 0);
        let error = write.write(b"late").await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);
        drop(read);
        write.close_write().await.unwrap();
    }
    within(async {
        let (a, b) = tcp_pair().await;
        finish(a, b).await;
        let (a, b) = UnixStream::pair().unwrap();
        finish(a, b).await;
        let (a, b) = tcp_pair().await;
        let (_read, write) = a.into_split();
        finish(write, b).await;
        let (mut a, b) = tcp_pair().await;
        finish(a.split().1, b).await;
        let (a, b) = UnixStream::pair().unwrap();
        finish(BufReader::with_capacity(8, a).unwrap(), b).await;
        let (read, write) = ritsu::channel::pipe::pipe(8);
        finish(write, read).await;
    });
}

#[test]
fn close_write_wakes_a_pending_pipe_reader_and_defaults_to_unsupported() {
    struct Sink;
    impl AsyncWrite for Sink {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> std::io::Result<usize> {
            Ok(src.len())
        }
    }
    let ex = LocalExecutor::new();
    let (mut read, mut write) = ritsu::channel::pipe::pipe(1);
    let reader = ex.spawn_local(async move { read.read(&mut [0]).await.unwrap() });
    assert!(ex.tick());
    ex.run_until(timeout(LIMIT, async {
        write.close_write().await.unwrap();
        assert_eq!(reader.await.unwrap(), 0);
        Sink.flush().await.unwrap();
        let error = Sink.close_write().await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
    }))
    .unwrap();
}
