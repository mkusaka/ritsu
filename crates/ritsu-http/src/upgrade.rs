//! Streams that no longer carry HTTP.
use crate::{client::ClientConnection, proto::ResponseHead};
use ritsu::io::{AsyncRead, AsyncWrite};
use std::{fmt, io};

/// The byte stream left after switching protocols.
///
/// Reads return the bytes received together with the last HTTP message
/// first. Writes go directly to the stream. HTTP timeouts no longer apply.
/// Cancellation behaves as for the inner stream.
pub struct Upgraded<S> {
    stream: S,
    early: Vec<u8>,
    start: usize,
}

impl<S> fmt::Debug for Upgraded<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Upgraded")
            .field("early", &(self.early.len() - self.start))
            .finish_non_exhaustive()
    }
}

impl<S> Upgraded<S> {
    pub(crate) fn new((stream, early): (S, Vec<u8>)) -> Self {
        Self {
            stream,
            early,
            start: 0,
        }
    }

    /// The stream and the received bytes that have not been read yet. Those
    /// bytes precede anything the stream returns.
    pub fn into_parts(mut self) -> (S, Vec<u8>) {
        self.early.drain(..self.start);
        (self.stream, self.early)
    }
}

impl<S: AsyncRead> AsyncRead for Upgraded<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let early = &self.early[self.start..];
        if early.is_empty() {
            return self.stream.read(dst).await;
        }
        let count = early.len().min(dst.len());
        dst[..count].copy_from_slice(&early[..count]);
        self.start += count;
        if self.start == self.early.len() {
            self.early = Vec::new();
            self.start = 0;
        }
        Ok(count)
    }
    async fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> io::Result<usize> {
        if self.start == self.early.len() {
            return self.stream.read_append(dst, limit).await;
        }
        let start = dst.len();
        dst.resize(start + limit.min(self.early.len() - self.start), 0);
        // This part does not wait.
        self.read(&mut dst[start..]).await
    }
}

impl<S: AsyncWrite> AsyncWrite for Upgraded<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.stream.write(src).await
    }
    async fn write_vectored<'a>(&'a mut self, parts: &'a [io::IoSlice<'a>]) -> io::Result<usize> {
        self.stream.write_vectored(parts).await
    }
    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.stream.flush().await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.stream.close_write().await
    }
}

/// The server's answer to a request to leave HTTP.
pub enum Upgrade<S> {
    /// The stream now belongs to the other protocol.
    Accepted(ResponseHead, Upgraded<S>),
    /// An ordinary response. Its body can be read from the connection, which
    /// may be reusable afterwards.
    Refused(ResponseHead, Box<ClientConnection<S>>),
}
