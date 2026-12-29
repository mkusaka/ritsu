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

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn pending_readers_survive_cancellation_peer_drain_and_close() {
    within(async {
        for reset in [false, true] {
            let (mut reader, mut peer) = tcp_pair().await;
            let mut first = PollState::new();
            let mut second = PollState::new();
            let mut cancelled = PollState::new();
            let mut buf = [0];
            poll_fn(|cx| {
                for state in [&mut first, &mut second, &mut cancelled] {
                    for _ in 0..2 {
                        assert!(reader.poll_read(state, cx, &mut buf).is_pending());
                    }
                }
                std::task::Poll::Ready(())
            })
            .await;
            drop(cancelled);
            peer.write_all(b"x").await.unwrap();
            assert_eq!(
                poll_fn(|cx| reader.poll_read(&mut first, cx, &mut buf))
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(buf, *b"x");
            poll_fn(|cx| {
                assert!(reader.poll_read(&mut second, cx, &mut buf).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            if reset {
                peer.set_linger(Some(Duration::ZERO)).unwrap();
            }
            drop(peer);
            let result = poll_fn(|cx| reader.poll_read(&mut second, cx, &mut buf)).await;
            if reset {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::ConnectionReset);
            } else {
                assert_eq!(result.unwrap(), 0);
            }
        }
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

/// A read of nothing returns at once, whatever the state of the stream. Linux answers such a call
/// with EAGAIN while nothing is there, and macOS with zero.
#[test]
fn an_empty_buffer_reads_zero_at_once() {
    async fn at_once(name: &str, read: impl Future<Output = std::io::Result<usize>>) {
        let mut read = std::pin::pin!(read);
        let first = poll_fn(|cx| std::task::Poll::Ready(read.as_mut().poll(cx))).await;
        match first {
            std::task::Poll::Ready(result) => assert_eq!(result.unwrap(), 0, "{name}"),
            std::task::Poll::Pending => panic!("{name} waits"),
        }
    }
    macro_rules! check {
        ($stream:ident, $state:literal) => {
            at_once(concat!("read, ", $state), $stream.read(&mut [])).await;
            at_once(
                concat!("trait, ", $state),
                AsyncRead::read(&mut $stream, &mut []),
            )
            .await;
            let mut state = PollState::new();
            let poll = poll_fn(|cx| $stream.poll_read(&mut state, cx, &mut []));
            at_once(concat!("poll_read, ", $state), poll).await;
            let mut half = $stream.split().0;
            at_once(concat!("half, ", $state), half.read(&mut [])).await;
            at_once(concat!("no parts, ", $state), half.read_vectored(&mut [])).await;
            let mut parts = [IoSliceMut::new(&mut []), IoSliceMut::new(&mut [])];
            at_once(
                concat!("empty parts, ", $state),
                half.read_vectored(&mut parts),
            )
            .await;
            let mut state = PollState::new();
            let poll = poll_fn(|cx| half.poll_read(&mut state, cx, &mut []));
            at_once(concat!("half, poll_read, ", $state), poll).await;
        };
    }
    macro_rules! streams {
        ($pair:expr) => {
            let (mut a, mut b) = $pair;
            check!(a, "nothing there");
            // An empty part beside another one changes nothing.
            b.write_all(b"xy").await.unwrap();
            let mut byte = [0];
            let mut parts = [IoSliceMut::new(&mut []), IoSliceMut::new(&mut byte)];
            assert_eq!(a.split().0.read_vectored(&mut parts).await.unwrap(), 1);
            check!(a, "a byte there");
            let mut rest = [0; 2];
            assert_eq!(a.read(&mut rest).await.unwrap(), 1);
            drop(b);
            assert_eq!(a.read(&mut rest).await.unwrap(), 0);
            check!(a, "after the end");
        };
    }
    within(async {
        streams!(tcp_pair().await);
        streams!(UnixStream::pair().unwrap());
        let (a, b) = tcp_pair().await;
        at_once("peek", a.peek(&mut [])).await;
        // Closed with unread bytes, so the peer gets a reset.
        let (mut a, mut b2) = (a, b);
        a.write_all(b"unread").await.unwrap();
        b2.read_exact(&mut [0; 1]).await.unwrap();
        drop(b2);
        assert_eq!(
            a.read(&mut [0; 1]).await.unwrap_err().kind(),
            ErrorKind::ConnectionReset
        );
        check!(a, "after a reset");
    });
}

/// A datagram is one unit, so an empty buffer takes it and loses its bytes.
#[test]
fn an_empty_buffer_still_takes_a_datagram() {
    within(async {
        let socket = ritsu::io::UdpSocket::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let client = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        // Nothing is there yet, so it waits.
        let waits = timeout(Duration::from_millis(20), socket.recv_from(&mut []));
        assert!(waits.await.is_err());
        let address = socket.local_addr().unwrap();
        client.send_to(b"lost", address).unwrap();
        client.send_to(b"next", address).unwrap();
        assert_eq!(socket.recv_from(&mut []).await.unwrap().0, 0);
        let mut packet = [0; 9];
        assert_eq!(socket.recv_from(&mut packet).await.unwrap().0, 4);
        assert_eq!(&packet[..4], b"next");

        let (a, b) = ritsu::io::UnixDatagram::pair().unwrap();
        let waits = timeout(Duration::from_millis(20), b.recv(&mut []));
        assert!(waits.await.is_err());
        a.send(b"lost").await.unwrap();
        a.send(b"next").await.unwrap();
        assert_eq!(b.recv(&mut []).await.unwrap(), 0);
        assert_eq!(b.recv(&mut packet).await.unwrap(), 4);
        assert_eq!(&packet[..4], b"next");
    });
}
