use ritsu::{
    io::{AsyncRead, AsyncWrite, TcpListener, TcpStream},
    time::timeout,
    LocalExecutor,
};
use ritsu_compat::{Compat, FromTokio};
use std::time::Duration;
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
