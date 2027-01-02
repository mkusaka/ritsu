//! Reads that append to a vector and writes from several buffers, through every
//! kind of stream half.
use ritsu::{
    io::{append_some, AsyncRead, AsyncWrite, TcpListener, TcpStream},
    time::timeout,
    LocalExecutor,
};
use std::{
    future::Future,
    io,
    task::{Context, Poll, Waker},
    time::Duration,
};

fn run<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(30), future))
        .expect("the test made no progress")
}

fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
    std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop()))
}

/// Exchange a few bytes, with cancelled reads in between.
async fn check(mut reader: impl AsyncRead, mut writer: impl AsyncWrite) {
    let mut out = b"before".to_vec();
    out.shrink_to_fit();
    assert_eq!(reader.read_append_window(), 64 * 1024);
    for limit in [1, reader.read_append_window(), 100_000] {
        assert!(poll_once(reader.read_append(&mut out, limit)).is_pending());
        assert_eq!(out, b"before");
    }
    assert_eq!(out.capacity(), 6, "a wait takes no memory");
    assert!(writer.is_write_vectored());
    let parts = [&b""[..], b" and", b"", b" after"].map(io::IoSlice::new);
    assert_eq!(writer.write_vectored(&parts).await.unwrap(), 10);
    let mut expected = b"before".to_vec();
    for limit in [4, 100_000] {
        let start = out.len();
        let count = reader.read_append(&mut out, limit).await.unwrap();
        assert!(count <= limit && out.len() == start + count);
    }
    expected.extend_from_slice(b" and after");
    assert_eq!(out, expected);
    assert_eq!(reader.read_append(&mut out, 0).await.unwrap(), 0);
    writer.close_write().await.unwrap();
    drop(writer);
    assert_eq!(reader.read_append(&mut out, 9).await.unwrap(), 0);
    assert_eq!(out, expected);
}

#[test]
fn sockets_append_what_arrived_and_wait_without_memory() {
    run(async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (far, _) = listener.accept().await.unwrap();
        check(near, far).await;

        let near = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (far, _) = listener.accept().await.unwrap();
        let (reader, _keep) = near.into_split();
        check(reader, far.into_split().1).await;
        #[cfg(unix)]
        {
            let (near, far) = ritsu::io::UnixStream::pair().unwrap();
            check(near, far).await;
        }
    });
}

/// Ready with a wrong or right count, or never.
struct Fixed(Option<usize>);
impl AsyncRead for Fixed {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        dst.fill(7);
        match self.0 {
            Some(count) => Ok(count),
            None => std::future::pending().await,
        }
    }
}

#[test]
fn the_default_leaves_nothing_behind() {
    let mut out = vec![1];
    assert!(poll_once(Fixed(None).read_append(&mut out, 5)).is_pending());
    assert_eq!(out, [1]);
    let Poll::Ready(Err(error)) = poll_once(Fixed(Some(6)).read_append(&mut out, 5)) else {
        panic!("a count beyond the limit was accepted");
    };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(out, [1]);
    assert!(matches!(
        poll_once(Fixed(Some(2)).read_append(&mut out, 5)),
        Poll::Ready(Ok(2))
    ));
    assert_eq!(out, [1, 7, 7]);
}

/// Appends and reports numbers of its own.
struct Claims {
    change: fn(&mut Vec<u8>),
    result: Result<usize, io::ErrorKind>,
}
impl AsyncRead for Claims {
    async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
        unreachable!()
    }
    async fn read_append<'a>(&'a mut self, dst: &'a mut Vec<u8>, _: usize) -> io::Result<usize> {
        (std::mem::replace(&mut self.change, |_| {}))(dst);
        std::mem::replace(&mut self.result, Ok(1)).map_err(Into::into)
    }
}

#[test]
fn append_some_rejects_a_count_that_is_not_what_was_appended() {
    type Case = (&'static str, fn(&mut Vec<u8>), Result<usize, io::ErrorKind>);
    let cases: [Case; 8] = [
        ("false progress", |_| {}, Ok(3)),
        ("false EOF", |dst| dst.push(7), Ok(0)),
        ("short growth", |dst| dst.extend([7; 2]), Ok(3)),
        ("extra growth", |dst| dst.extend([7; 3]), Ok(2)),
        ("over limit", |dst| dst.extend([7; 6]), Ok(6)),
        ("shrink", Vec::clear, Ok(0)),
        ("replace with shorter vector", |dst| *dst = vec![7], Ok(1)),
        (
            "interrupted growth",
            |dst| dst.push(7),
            Err(io::ErrorKind::Interrupted),
        ),
    ];
    for (case, change, result) in cases {
        let mut claims = Claims { change, result };
        let mut out = vec![1, 2];
        let Poll::Ready(Err(error)) = poll_once(append_some(&mut claims, &mut out, 5)) else {
            panic!("accepted {case}");
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{case}");
    }
}

#[test]
fn a_limit_beyond_the_memory_is_an_error() {
    for limit in [usize::MAX, isize::MAX as usize + 1] {
        for before in [vec![], vec![1]] {
            let mut out = before.clone();
            let read = poll_once(Fixed(Some(1)).read_append(&mut out, limit));
            assert!(matches!(read, Poll::Ready(Err(_))));
            assert_eq!(out, before);
        }
    }
}

#[test]
fn the_default_writes_from_the_first_buffer_with_data() {
    struct Sink(Vec<u8>, usize);
    impl AsyncWrite for Sink {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            self.0.extend_from_slice(src);
            Ok(src.len() + self.1)
        }
    }
    let mut sink = Sink(Vec::new(), 0);
    assert!(!sink.is_write_vectored());
    let parts = [&b""[..], b"ab", b"cd"].map(io::IoSlice::new);
    let written = poll_once(sink.write_vectored(&parts));
    assert!(matches!(written, Poll::Ready(Ok(2))));
    assert!(matches!(
        poll_once(sink.write_vectored(&[])),
        Poll::Ready(Ok(0))
    ));
    assert_eq!(sink.0, b"ab");
    // The count fits the concatenation, but not the slice the fallback gave write.
    sink.1 = 1;
    let Poll::Ready(Err(error)) = poll_once(sink.write_vectored(&parts)) else {
        panic!("accepted a count beyond the first slice");
    };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}
