use futures_util::io::{
    copy, AllowStdIo, AsyncReadExt as _, AsyncWriteExt as _, BufWriter, Cursor,
};
use ritsu::{
    io::{AsyncRead, AsyncWrite, BufReader, TcpListener, TcpStream, Transfer},
    time::timeout,
    LocalExecutor,
};
use ritsu_compat::{Compat, FromFutures};
use std::{
    future::Future,
    io::{ErrorKind, IoSlice},
    time::Duration,
};

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(20), future))
        .expect("test timed out")
}
async fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    (client, listener.accept().await.unwrap().0)
}

// The peer has sent nothing more, but nothing says that a futures_io stream has looked.
#[test]
fn an_idle_connection_is_not_reused() {
    use ritsu_http::{
        proto::{Headers, Method},
        ClientConnection, ConnectionConfig, Error,
    };
    within(async {
        let (near, mut far) = pair().await;
        let stream = FromFutures::new(Compat::new(near));
        let mut client = ClientConnection::new(stream, ConnectionConfig::default());
        let mut host = Headers::new();
        host.append("Host", "a").unwrap();
        let answer = async {
            let mut request = [0; 256];
            assert!(far.read(&mut request).await.unwrap() > 0);
            far.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .unwrap();
        };
        let ask = async {
            client.send(&Method::Get, "/", &host, b"").await.unwrap();
            assert_eq!(client.read_to_end(2).await.unwrap(), b"ok");
        };
        ritsu::future::join(answer, ask).await;
        let second = client.send(&Method::Get, "/", &host, b"").await;
        assert!(matches!(second, Err(Error::InvalidState(_))));
    });
}

#[test]
fn a_look_reaches_a_cached_reader_through_both_adapters() {
    use ritsu::io::{PollRead, PollState};
    use std::{
        io,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    struct CachedMiss;
    impl PollRead for CachedMiss {
        fn poll_read(
            &mut self,
            _: &mut PollState,
            _: &mut Context<'_>,
            dst: &mut [u8],
        ) -> Poll<io::Result<usize>> {
            if !ritsu::internal::budget::looks() {
                return Poll::Pending;
            }
            dst[0] = b'x';
            Poll::Ready(Ok(1))
        }
    }

    let mut stream = FromFutures::new(Compat::new(CachedMiss));
    let mut byte = [0];
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut read = pin!(AsyncRead::read(&mut stream, &mut byte));
        assert!(read.as_mut().poll(&mut cx).is_pending());
        let observed = ritsu::coop::look(|| read.as_mut().poll(&mut cx));
        assert!(matches!(observed, Poll::Ready(Ok(1))));
    }
    assert_eq!(byte, *b"x");
}

#[test]
fn transient_read_errors_schedule_a_retry() {
    use ritsu::io::{PollRead, PollState};
    use std::task::{Context, Poll};

    struct Reader(Option<ErrorKind>);
    impl PollRead for Reader {
        fn poll_read(
            &mut self,
            _: &mut PollState,
            _: &mut Context<'_>,
            dst: &mut [u8],
        ) -> Poll<std::io::Result<usize>> {
            if let Some(kind) = self.0.take() {
                return Poll::Ready(Err(kind.into()));
            }
            dst[0] = 42;
            Poll::Ready(Ok(1))
        }
    }

    within(async {
        for kind in [ErrorKind::Interrupted, ErrorKind::WouldBlock] {
            let mut reader = Compat::new(Reader(Some(kind)));
            let mut byte = [0];
            assert_eq!(reader.read(&mut byte).await.unwrap(), 1);
            assert_eq!(byte, [42]);
        }
    });
}

#[test]
fn persistent_transient_errors_leave_the_worker_available() {
    use ritsu::io::{PollRead, PollState};
    use std::{
        sync::mpsc,
        task::{Context, Poll},
    };

    struct Retry(usize, mpsc::Sender<()>);
    impl PollRead for Retry {
        fn poll_read(
            &mut self,
            _: &mut PollState,
            _: &mut Context<'_>,
            _: &mut [u8],
        ) -> Poll<std::io::Result<usize>> {
            self.0 += 1;
            if self.0 == 64 {
                self.1.send(()).unwrap();
            }
            let kind = if self.0 % 2 == 0 {
                ErrorKind::Interrupted
            } else {
                ErrorKind::WouldBlock
            };
            Poll::Ready(Err(kind.into()))
        }
    }

    let rt = ritsu::Runtime::new(1, 4).unwrap();
    let (tx, rx) = mpsc::channel();
    let retry = rt
        .spawn(async move { Compat::new(Retry(0, tx)).read(&mut [0]).await })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(20)).unwrap();
    within(async {
        rt.spawn(async {}).unwrap().await.unwrap();
        retry.abort();
        assert!(retry.await.unwrap_err().is_cancelled());
    });
}

#[test]
fn ritsu_stream_round_trip_through_futures_io() {
    const TOTAL: usize = 1 << 20;
    let ex = LocalExecutor::new();
    ex.run_until(timeout(Duration::from_secs(20), async {
        let (client, server) = pair().await;
        // One wrapper per half on the server, one shared wrapper on the client.
        let (read, write) = server.into_split();
        let echo = ex.spawn_local(async move {
            let mut write = Compat::new(write);
            let n = copy(Compat::new(read), &mut write).await.unwrap();
            write.close().await.unwrap();
            n
        });
        let (mut read, mut write) = Compat::new(client).split();
        let sender = ex.spawn_local(async move {
            write.write_all(&vec![9; TOTAL]).await.unwrap();
            write.flush().await.unwrap();
            write.close().await.unwrap();
        });
        let mut bytes = Vec::new();
        read.read_to_end(&mut bytes).await.unwrap();
        assert!(bytes.len() == TOTAL && bytes.iter().all(|&b| b == 9));
        assert_eq!(echo.await.unwrap(), TOTAL as u64);
        sender.await.unwrap();
    }))
    .unwrap();
}

#[test]
fn cancelled_read_keeps_data_and_the_stream_can_be_unwrapped() {
    within(async {
        let (client, mut server) = pair().await;
        let mut client = Compat::new(client);
        let mut bytes = [0; 8];
        assert!(timeout(Duration::from_millis(1), client.read(&mut bytes))
            .await
            .is_err());
        server.write_all(b"ab").await.unwrap();
        assert_eq!(client.read(&mut bytes[..1]).await.unwrap(), 1);
        let parts = [IoSlice::new(b"x"), IoSlice::new(b"y")];
        assert_eq!(client.write_vectored(&parts).await.unwrap(), 2);
        // Nothing was read ahead.
        let mut client = client.into_inner();
        client.read_exact(&mut bytes[1..2]).await.unwrap();
        assert_eq!(&bytes[..2], b"ab");
        server.read_exact(&mut bytes[..2]).await.unwrap();
        assert_eq!(&bytes[..2], b"xy");
    });
}

#[test]
fn futures_stream_gets_ritsu_traits() {
    let mut wrapper = FromFutures::new(vec![1]);
    wrapper.get_mut().push(2);
    assert_eq!(wrapper.get_ref(), &[1, 2]);
    assert_eq!(wrapper.into_inner(), [1, 2]);
    within(async {
        let source = FromFutures::new(Cursor::new(b"line one\nrest".to_vec()));
        let mut lines = BufReader::with_capacity(4, source).unwrap();
        let mut line = Vec::new();
        lines.read_until(b'\n', &mut line, 64).await.unwrap();
        assert_eq!(line, b"line one\n");

        let mut sink = FromFutures::new(BufWriter::new(AllowStdIo::new(Vec::new())));
        Transfer::new(&b"buffered"[..])
            .write_all(&mut sink)
            .await
            .unwrap();
        assert!(sink.get_ref().get_ref().get_ref().is_empty());
        sink.flush().await.unwrap();
        assert_eq!(sink.get_ref().get_ref().get_ref(), b"buffered");
        sink.close_write().await.unwrap();

        // Both adapters together still speak to a socket and report errors.
        let (client, server) = pair().await;
        let mut client = FromFutures::new(Compat::new(client));
        let mut server = FromFutures::new(Compat::new(server));
        AsyncWrite::write(&mut client, b"z").await.unwrap();
        client.close_write().await.unwrap();
        let mut bytes = [0; 2];
        assert_eq!(AsyncRead::read(&mut server, &mut bytes).await.unwrap(), 1);
        assert_eq!(AsyncRead::read(&mut server, &mut bytes).await.unwrap(), 0);
        let error = AsyncWrite::write(&mut client, b"late").await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);
    });
}

#[test]
fn vectored_writes_reach_the_futures_stream_in_one_call() {
    within(async {
        let (client, mut server) = pair().await;
        let mut client = FromFutures::new(Compat::new(client));
        let parts = [IoSlice::new(b"ab"), IoSlice::new(b"cde")];
        // The default would write only the first buffer.
        assert_eq!(
            AsyncWrite::write_vectored(&mut client, &parts)
                .await
                .unwrap(),
            5
        );
        let mut bytes = [0; 5];
        server.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"abcde");
    });
}

#[test]
fn a_count_beyond_the_buffer_is_an_error() {
    use ritsu::io::{PollRead, PollState};
    use std::{
        pin::Pin,
        task::{Context, Poll, Waker},
    };
    struct TooMuch;
    impl PollRead for TooMuch {
        fn poll_read(
            &mut self,
            _: &mut PollState,
            _: &mut Context<'_>,
            dst: &mut [u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Ok(dst.len() + 1))
        }
    }
    let mut stream = Compat::new(TooMuch);
    let cx = &mut Context::from_waker(Waker::noop());
    let mut bytes = [0; 8];
    let read = futures_io::AsyncRead::poll_read(Pin::new(&mut stream), cx, &mut bytes);
    assert!(matches!(read, Poll::Ready(Err(e)) if e.kind() == ErrorKind::InvalidData));
}
