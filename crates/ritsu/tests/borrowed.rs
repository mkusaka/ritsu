//! A mutable reference to a stream is a stream. Every method has to reach the stream
//! itself, because a default would hide what it can do.
use ritsu::{
    fs::AsyncSeek,
    io::{
        AsyncBufRead, AsyncRead, AsyncWrite, BufferPool, OwnedBuffer, PollRead, PollState,
        PollWrite,
    },
    LocalExecutor,
};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    io::{self, IoSlice, SeekFrom},
    task::{Context, Poll, Waker},
};

/// Overrides every method and notes its name.
#[derive(Default)]
struct Noting(RefCell<BTreeSet<&'static str>>);
impl Noting {
    fn note(&self, name: &'static str) {
        self.0.borrow_mut().insert(name);
    }
}

impl AsyncRead for Noting {
    async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
        self.note("read");
        Ok(1)
    }
    async fn read_append<'a>(&'a mut self, _: &'a mut Vec<u8>, _: usize) -> io::Result<usize> {
        self.note("read_append");
        Ok(2)
    }
    fn read_append_window(&self) -> usize {
        self.note("read_append_window");
        8192
    }
    async fn read_owned(&mut self, buffer: OwnedBuffer) -> (io::Result<usize>, OwnedBuffer) {
        self.note("read_owned");
        (Ok(3), buffer)
    }
}
impl AsyncWrite for Noting {
    async fn write<'a>(&'a mut self, _: &'a [u8]) -> io::Result<usize> {
        self.note("write");
        Ok(4)
    }
    async fn write_vectored<'a>(&'a mut self, _: &'a [IoSlice<'a>]) -> io::Result<usize> {
        self.note("write_vectored");
        Ok(5)
    }
    fn is_write_vectored(&self) -> bool {
        self.note("is_write_vectored");
        true
    }
    async fn write_owned(
        &mut self,
        buffer: OwnedBuffer,
        _: usize,
    ) -> (io::Result<usize>, OwnedBuffer) {
        self.note("write_owned");
        (Ok(6), buffer)
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.note("flush");
        Ok(())
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.note("close_write");
        Ok(())
    }
}

impl AsyncBufRead for Noting {
    async fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.note("fill_buf");
        Ok(b"seven")
    }
    fn consume(&mut self, length: usize) -> io::Result<()> {
        self.note("consume");
        assert_eq!(length, 8);
        Ok(())
    }
}
impl AsyncSeek for Noting {
    async fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.note("seek");
        assert_eq!(position, SeekFrom::End(9));
        Ok(10)
    }
}

type Cx<'a, 'b> = &'a mut Context<'b>;
impl PollRead for Noting {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        _: Cx<'_, '_>,
        _: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        self.note("poll_read");
        Poll::Ready(Ok(1))
    }
}
impl PollWrite for Noting {
    fn poll_write(
        &mut self,
        _: &mut PollState,
        _: Cx<'_, '_>,
        _: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.note("poll_write");
        Poll::Ready(Ok(2))
    }
    fn poll_write_vectored(
        &mut self,
        _: &mut PollState,
        _: Cx<'_, '_>,
        _: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.note("poll_write_vectored");
        Poll::Ready(Ok(3))
    }
    fn poll_flush(&mut self, _: &mut PollState, _: Cx<'_, '_>) -> Poll<io::Result<()>> {
        self.note("poll_flush");
        Poll::Ready(Ok(()))
    }
    fn poll_close_write(&mut self, _: &mut PollState, _: Cx<'_, '_>) -> Poll<io::Result<()>> {
        self.note("poll_close_write");
        Poll::Ready(Ok(()))
    }
}

/// The names of the methods in the declaration of a trait. A method that is added
/// later therefore fails here until it is forwarded and noted.
fn declared(source: &'static str, name: &str) -> BTreeSet<&'static str> {
    let start = source.find(&format!("pub trait {name}: ")).unwrap();
    let body = &source[start..];
    let body = &body[..body.find("\n}").unwrap()];
    let methods = body.split("\n    fn ").skip(1);
    methods
        .map(|method| method.split(['(', '<']).next().unwrap())
        .collect()
}

#[test]
fn every_method_reaches_a_borrowed_stream() {
    async fn call(mut stream: impl AsyncRead + AsyncWrite, buffer: OwnedBuffer) {
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 1);
        assert_eq!(stream.read_append(&mut Vec::new(), 1).await.unwrap(), 2);
        assert_eq!(stream.read_append_window(), 8192);
        let (count, buffer) = stream.read_owned(buffer).await;
        assert_eq!(count.unwrap(), 3);
        assert_eq!(stream.write(b"a").await.unwrap(), 4);
        assert_eq!(stream.write_vectored(&[]).await.unwrap(), 5);
        assert!(stream.is_write_vectored());
        assert_eq!(stream.write_owned(buffer, 1).await.0.unwrap(), 6);
        stream.flush().await.unwrap();
        stream.close_write().await.unwrap();
    }
    let mut stream = Noting::default();
    let buffer = BufferPool::new(1, 1).unwrap().try_acquire().unwrap();
    LocalExecutor::new().run_until(call(&mut stream, buffer));
    let source = include_str!("../src/io.rs");
    let mut expected = declared(source, "AsyncRead");
    expected.extend(declared(source, "AsyncWrite"));
    assert_eq!(*stream.0.borrow(), expected);
}

#[test]
fn buffered_reads_and_seeks_reach_a_borrowed_stream() {
    async fn call(mut stream: impl AsyncBufRead + AsyncSeek) {
        assert_eq!(stream.fill_buf().await.unwrap(), b"seven");
        stream.consume(8).unwrap();
        assert_eq!(stream.seek(SeekFrom::End(9)).await.unwrap(), 10);
    }
    let mut stream = Noting::default();
    LocalExecutor::new().run_until(call(&mut stream));
    let mut expected = declared(include_str!("../src/io/buffered.rs"), "AsyncBufRead");
    expected.extend(declared(include_str!("../src/fs.rs"), "AsyncSeek"));
    assert_eq!(*stream.0.borrow(), expected);
}

#[test]
fn every_poll_reaches_a_borrowed_stream() {
    fn call(mut stream: impl PollRead + PollWrite) {
        let (mut state, mut cx) = (PollState::new(), Context::from_waker(Waker::noop()));
        let (state, cx) = (&mut state, &mut cx);
        assert!(matches!(
            stream.poll_read(state, cx, &mut [0]),
            Poll::Ready(Ok(1))
        ));
        assert!(matches!(
            stream.poll_write(state, cx, b"a"),
            Poll::Ready(Ok(2))
        ));
        assert!(matches!(
            stream.poll_write_vectored(state, cx, &[]),
            Poll::Ready(Ok(3))
        ));
        assert!(stream.poll_flush(state, cx).is_ready());
        assert!(stream.poll_close_write(state, cx).is_ready());
    }
    let mut stream = Noting::default();
    call(&mut stream);
    let source = include_str!("../src/io/polling.rs");
    let mut expected = declared(source, "PollRead");
    expected.extend(declared(source, "PollWrite"));
    assert_eq!(*stream.0.borrow(), expected);
}
