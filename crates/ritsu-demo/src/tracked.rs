//! Counts live connections. The server reports connections only when it ends,
//! so the count has to travel with the stream.
use ritsu::io::{AsyncRead, AsyncWrite};
use std::{
    future::Future,
    io,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// Adds one to a gauge until dropped.
pub struct Guard(Arc<AtomicUsize>);
impl Guard {
    pub fn new(gauge: &Arc<AtomicUsize>) -> Self {
        gauge.fetch_add(1, Ordering::Relaxed);
        Self(gauge.clone())
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A stream that counts as a connection while it exists.
pub struct Tracked<S> {
    pub stream: S,
    pub guard: Guard,
}

impl<S: AsyncRead> AsyncRead for Tracked<S> {
    fn read<'a>(
        &'a mut self,
        dst: &'a mut [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        self.stream.read(dst)
    }
}

impl<S: AsyncWrite> AsyncWrite for Tracked<S> {
    fn write<'a>(
        &'a mut self,
        src: &'a [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        self.stream.write(src)
    }
    fn flush(&mut self) -> impl Future<Output = io::Result<()>> + Send + '_ {
        self.stream.flush()
    }
    fn close_write(&mut self) -> impl Future<Output = io::Result<()>> + Send + '_ {
        self.stream.close_write()
    }
}
