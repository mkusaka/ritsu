use ritsu::{
    io::{timeout, AsyncRead, AsyncWrite, Listener, Stream},
    LocalExecutor,
};
use ritsu_compat::{Compat, FromTokio};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[test]
fn both_directions_work_without_a_tokio_runtime() {
    const TOTAL: usize = 1 << 20;
    let ex = LocalExecutor::new();
    ex.run_until(timeout(Duration::from_secs(20), async {
        let listener = Listener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let client = Stream::connect(listener.local_addr().unwrap())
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
        AsyncWrite::flush(&mut a).await.unwrap();
        AsyncWrite::close_write(&mut a).await.unwrap();
        assert_eq!(AsyncRead::read(&mut b, &mut bytes).await.unwrap(), 4);
        assert_eq!(&bytes[..4], b"long");
        assert_eq!(AsyncRead::read(&mut b, &mut bytes).await.unwrap(), 0);
    }))
    .unwrap();
}
