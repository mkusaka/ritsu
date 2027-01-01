#[path = "../../ritsu-tls/tests/common/mod.rs"]
mod certificates;
use certificates::{name, Authority};
use ritsu::{
    future::{race, try_join},
    io::{AsyncRead, AsyncWrite, TcpListener, TcpStream, Transfer},
    time::timeout,
    LocalExecutor,
};
use ritsu_compat::{Compat, FromTokio};
use ritsu_http::{
    proto::{Headers, Method},
    ClientConnection, ConnectionConfig,
};
use ritsu_tls::{Acceptor, Connector, Unsplit};
use std::{
    future::{pending, Future},
    io::IoSlice,
    pin::pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
    time::Duration,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[test]
fn both_directions_work_without_a_tokio_runtime() {
    let mut nested = FromTokio::new(Compat::new(vec![1]));
    nested.get_mut().get_mut().push(2);
    assert_eq!(nested.get_ref().get_ref(), &[1, 2]);
    assert_eq!(nested.into_inner().into_inner(), [1, 2]);
    const TOTAL: usize = 1 << 20;
    let ex = LocalExecutor::new();
    ex.run_until(timeout(Duration::from_secs(20), async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let echo = ex.spawn_local(async move {
            let (mut read, mut write) = tokio::io::split(Compat::new(server));
            let n = tokio::io::copy(&mut read, &mut write).await.unwrap();
            write.shutdown().await.unwrap();
            n
        });
        let (mut read, mut write) = tokio::io::split(Compat::new(client));
        let sender = ex.spawn_local(async move {
            write.write_all(&vec![5; TOTAL]).await.unwrap();
            write.shutdown().await.unwrap();
        });
        let mut bytes = Vec::new();
        read.read_to_end(&mut bytes).await.unwrap();
        assert!(bytes.len() == TOTAL && bytes.iter().all(|&b| b == 5));
        assert_eq!(echo.await.unwrap(), TOTAL as u64);
        sender.await.unwrap();

        // An in-memory Tokio stream with Ritsu's traits.
        let (a, b) = tokio::io::duplex(4);
        let (mut a, mut b) = (FromTokio::new(a), FromTokio::new(b));
        let mut bytes = [0; 8];
        let early = timeout(
            Duration::from_millis(1),
            AsyncRead::read(&mut b, &mut bytes),
        );
        assert!(early.await.is_err());
        assert_eq!(AsyncWrite::write(&mut a, b"longer").await.unwrap(), 4);
        // The four-byte pipe is full. Cancelling a write must leave only "long".
        assert!(timeout(Duration::ZERO, AsyncWrite::write(&mut a, b"x"))
            .await
            .is_err());
        AsyncWrite::flush(&mut a).await.unwrap();
        AsyncWrite::close_write(&mut a).await.unwrap();
        assert_eq!(AsyncRead::read(&mut b, &mut bytes).await.unwrap(), 4);
        assert_eq!(&bytes[..4], b"long");
        assert_eq!(AsyncRead::read(&mut b, &mut bytes).await.unwrap(), 0);
    }))
    .unwrap();
}

/// Tokio's duplex stream takes several buffers at once.
#[test]
fn vectored_writes_reach_the_inner_stream_in_one_call() {
    let (near, mut far) = tokio::io::duplex(16);
    let mut near = FromTokio::new(near);
    assert_eq!(
        near.is_write_vectored(),
        tokio::io::AsyncWrite::is_write_vectored(near.get_ref())
    );
    let parts = [std::io::IoSlice::new(b"ab"), std::io::IoSlice::new(b"cde")];
    LocalExecutor::new().run_until(async {
        assert_eq!(near.write_vectored(&parts).await.unwrap(), 5);
        let mut bytes = [0; 5];
        far.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"abcde");
    });
}

/// A library can borrow a stream for one step and leave it usable.
#[test]
fn a_borrowed_stream_can_be_wrapped() {
    let ex = LocalExecutor::new();
    ex.run_until(timeout(Duration::from_secs(20), async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let mut wrapped = Compat::new(&mut server);
        let mut first = [0];
        assert!(timeout(Duration::ZERO, wrapped.read(&mut first))
            .await
            .is_err());
        Compat::new(&mut client).write_all(b"ab").await.unwrap();
        client.write_all(b"c").await.unwrap();
        wrapped.read_exact(&mut first).await.unwrap();
        assert_eq!(&first, b"a");
        let mut rest = [0; 2];
        wrapped.into_inner().read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"bc");
        client.write_all(b"abc").await.unwrap();
        let mut bytes = [0; 3];
        Compat::new(&mut server)
            .read_exact(&mut bytes)
            .await
            .unwrap();
        assert_eq!(&bytes, b"abc");
    }))
    .unwrap();
}

/// Whether a second request may use the connection. Before it the server can send
/// surplus bytes, and the Tokio task can spend its budget.
async fn reuse(
    near: impl AsyncRead + AsyncWrite,
    mut far: impl AsyncRead + AsyncWrite,
    surplus: bool,
    spend: bool,
) -> bool {
    const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    let mut client = ClientConnection::new(near, ConnectionConfig::default());
    let mut host = Headers::new();
    host.append("Host", "localhost").unwrap();
    Transfer::new(OK).write_all(&mut far).await.unwrap();
    far.flush().await.unwrap();
    client.send(&Method::Get, "/1", &host, b"").await.unwrap();
    assert_eq!(client.read_to_end(2).await.unwrap(), b"ok");
    assert!(client.is_reusable());
    if surplus {
        Transfer::new(OK).write_all(&mut far).await.unwrap();
        far.flush().await.unwrap();
    }
    while spend && tokio::task::coop::has_budget_remaining() {
        tokio::task::coop::consume_budget().await;
    }
    let answer = async {
        let mut request = [0; 256];
        assert!(far.read(&mut request).await.unwrap() > 0);
        if !surplus {
            Transfer::new(OK).write_all(&mut far).await.unwrap();
            far.flush().await.unwrap();
        }
        pending().await
    };
    let ask = client.send(&Method::Get, "/2", &host, b"");
    race(async { ask.await.is_ok() }, answer).await
}

async fn reuse_plain_and_tls(surplus: bool, spend: bool) -> [bool; 2] {
    let pair = || {
        let (near, far) = tokio::io::duplex(1 << 16);
        (FromTokio::new(near), FromTokio::new(far))
    };
    let (near, far) = pair();
    let plain = reuse(near, far, surplus, spend).await;
    let ca = Authority::new();
    let (near, far) = pair();
    let (near, far) = try_join(
        Connector::new(Arc::new(ca.client())).connect(name("localhost"), Unsplit(near)),
        Acceptor::new(Arc::new(ca.server("localhost"))).accept(Unsplit(far)),
    )
    .await
    .unwrap();
    [plain, reuse(near, far, surplus, spend).await]
}

/// Tokio wakes a task without budget only after its poll. That must not pass for
/// an idle connection, and an idle connection must stay usable.
#[test]
fn an_idle_connection_is_reused_unless_input_may_be_waiting() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for (surplus, spend, expected) in [
        (false, false, true),
        (true, false, false),
        (true, true, false),
        // The check looks again in the next turn, which has budget.
        (false, true, true),
    ] {
        let seen = runtime.block_on(reuse_plain_and_tls(surplus, spend));
        assert_eq!(seen, [expected; 2], "surplus {surplus}, spend {spend}");
    }
    for surplus in [false, true] {
        let seen = LocalExecutor::new().run_until(reuse_plain_and_tls(surplus, false));
        assert_eq!(seen, [!surplus; 2], "on Ritsu, surplus {surplus}");
    }
}

/// Whether one poll ends the future, and whether it wakes its task before it returns.
fn look(future: impl Future) -> (bool, bool) {
    struct Woken(AtomicBool);
    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let woken = Arc::new(Woken(AtomicBool::new(false)));
    let waker = Waker::from(woken.clone());
    let ready = pin!(future)
        .poll(&mut Context::from_waker(&waker))
        .is_ready();
    (ready, woken.0.load(Ordering::Relaxed))
}

/// Every call through the adapter, in one poll of a Tokio task.
async fn spend_and_look() {
    let (near, mut far) = tokio::io::duplex(8);
    let mut near = FromTokio::new(near);
    let mut sink = FromTokio::new(tokio::io::sink());
    let mut byte = [0];
    assert_eq!(look(near.read(&mut byte)), (false, false), "nothing came");
    far.write_all(b"x").await.unwrap();
    while tokio::task::coop::has_budget_remaining() {
        tokio::task::coop::consume_budget().await;
    }
    assert_eq!(look(near.read(&mut byte)), (false, true), "read");
    assert_eq!(look(sink.write(b"x")), (false, true), "write");
    let parts = [IoSlice::new(b"x")];
    assert_eq!(look(sink.write_vectored(&parts)), (false, true), "parts");
    assert_eq!(look(sink.flush()), (false, true), "flush");
    assert_eq!(look(sink.close_write()), (false, true), "close");
}

#[test]
fn a_call_without_tokio_budget_wakes_within_its_poll() {
    use tokio::runtime::Builder;
    let single = Builder::new_current_thread().build().unwrap();
    single.block_on(spend_and_look());
    tokio::task::LocalSet::new().block_on(&single, async {
        tokio::task::spawn_local(spend_and_look()).await.unwrap();
    });
    let several = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    several.block_on(async {
        tokio::spawn(async {
            spend_and_look().await;
            // Blocking code has no budget to spend, so a read finds what is there.
            let (near, mut far) = tokio::io::duplex(8);
            let mut near = FromTokio::new(near);
            tokio::task::block_in_place(|| {
                let mut byte = [0];
                assert_eq!(look(near.read(&mut byte)), (false, false));
                assert_eq!(look(far.write_all(b"x")), (true, false));
                assert!(look(near.read(&mut byte)).0);
            });
        })
        .await
        .unwrap();
    });
    // Outside of Tokio there is no budget either.
    let mut near = FromTokio::new(tokio::io::duplex(8).0);
    assert!(look(near.read(&mut [0])).0, "the other end is gone");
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
    let mut dst = tokio::io::ReadBuf::new(&mut bytes);
    let read = tokio::io::AsyncRead::poll_read(Pin::new(&mut stream), cx, &mut dst);
    assert!(matches!(read, Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::InvalidData));
    assert!(dst.filled().is_empty());
}
