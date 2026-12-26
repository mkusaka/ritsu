use ritsu::{
    io::{AsyncRead, AsyncWrite, Transfer},
    LocalExecutor,
};
use std::{
    future::{pending, Future},
    io,
    task::{Context, Waker},
};
#[derive(Default)]
struct Sink(Vec<u8>, bool);
impl AsyncWrite for Sink {
    async fn write<'a>(&'a mut self, bytes: &'a [u8]) -> io::Result<usize> {
        if self.0.len() == 2 && !self.1 {
            self.1 = true;
            pending::<()>().await;
        }
        self.0.push(bytes[0]);
        Ok(1)
    }
}

#[test]
fn cancelled_writer_resumes_after_confirmed_prefix() {
    let mut sink = Sink::default();
    let mut cursor = Transfer::new(&b"abcd"[..]);
    {
        let mut op = std::pin::pin!(cursor.write_all(&mut sink));
        assert!(op
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(cursor.position(), 2);
    LocalExecutor::new()
        .run_until(cursor.write_all(&mut sink))
        .unwrap();
    assert_eq!(sink.0, b"abcd");
}

struct Count(usize);
impl AsyncRead for Count {
    async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
        Ok(self.0)
    }
}
impl AsyncWrite for Count {
    async fn write<'a>(&'a mut self, _: &'a [u8]) -> io::Result<usize> {
        Ok(self.0)
    }
}
#[test]
fn invalid_and_zero_counts_cannot_advance() {
    let ex = LocalExecutor::new();
    for (n, r, w) in [
        (
            usize::MAX,
            io::ErrorKind::InvalidData,
            io::ErrorKind::InvalidData,
        ),
        (0, io::ErrorKind::UnexpectedEof, io::ErrorKind::WriteZero),
    ] {
        let mut dst = [0; 4];
        let mut read = Transfer::new(&mut dst[..]);
        assert_eq!(
            ex.run_until(read.read_exact(&mut Count(n)))
                .unwrap_err()
                .kind(),
            r
        );
        assert_eq!(read.position(), 0);
        let mut write = Transfer::new(&dst[..]);
        assert_eq!(
            ex.run_until(write.write_all(&mut Count(n)))
                .unwrap_err()
                .kind(),
            w
        );
        assert_eq!(write.position(), 0);
    }
}
#[cfg(unix)]
#[test]
fn vectored_stream_and_eof_keep_exact_prefix() -> io::Result<()> {
    let (mut a, mut b) = ritsu::io::UnixStream::pair()?;
    LocalExecutor::new().run_until(async {
        a.write_all(b"abcdef").await?;
        a.shutdown(std::net::Shutdown::Write)?;
        let (mut first, mut second) = ([0; 1], [0; 2]);
        let n = b
            .read_vectored(&mut [
                io::IoSliceMut::new(&mut first),
                io::IoSliceMut::new(&mut second),
            ])
            .await?;
        assert!((1..=3).contains(&n));
        assert_eq!(&[first[0], second[0], second[1]][..n], &b"abc"[..n]);
        let mut bytes = [0; 7];
        let mut read = Transfer::new(&mut bytes[..]);
        assert_eq!(
            read.read_exact(&mut b).await.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(read.position(), 6 - n);
        assert_eq!(&read.into_inner()[..6 - n], &b"abcdef"[n..]);
        b.read_exact(&mut []).await
    })
}
