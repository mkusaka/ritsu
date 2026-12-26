//! Bounded byte-stream read-ahead. No parser or text encoding assumption.
use super::{AsyncRead, AsyncWrite};
use std::{future::Future, io};
include!("cursor.rs");
macro_rules! rust_items {($($i:item)*)=>{$($i)*};}
cursor_steps!(rust_items);
include!("delimiter_steps.rs");
delimiter_steps!(rust_items);

pub trait AsyncBufRead: AsyncRead {
    /// Return the unconsumed bytes of a single fill. Empty means EOF.
    fn fill_buf(&mut self) -> impl Future<Output = io::Result<&[u8]>> + Send + '_;
    /// Reject an over-consume without changing the cursor.
    fn consume(&mut self, length: usize) -> io::Result<()>;
}

pub struct BufReader<R> {
    source: R,
    bytes: Vec<u8>,
    begin: usize,
    end: usize,
}
impl<R: AsyncRead> BufReader<R> {
    pub fn with_capacity(capacity: usize, source: R) -> io::Result<Self> {
        if capacity == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(capacity)
            .map_err(io::Error::other)?;
        bytes.resize(capacity, 0);
        Ok(Self {
            source,
            bytes,
            begin: 0,
            end: 0,
        })
    }
    pub fn buffered(&self) -> &[u8] {
        &self.bytes[self.begin..self.end]
    }
    /// Preserve unread bytes in front of the remaining source.
    pub fn into_parts(mut self) -> (R, Vec<u8>) {
        self.bytes.copy_within(self.begin..self.end, 0);
        self.bytes.truncate(self.end - self.begin);
        (self.source, self.bytes)
    }
    /// Append through the delimiter, including it, or until EOF.
    /// The limit bounds the whole destination, including prior partial
    /// data. On cancellation or overflow, keep the collected prefix and
    /// leave the next byte unread. Resume with the same destination.
    /// Reaching the limit without a delimiter returns InvalidData
    /// immediately, without probing for EOF. Cancellation during a refill
    /// also depends on the underlying source's read semantics.
    pub async fn read_until(
        &mut self,
        delimiter: u8,
        dst: &mut Vec<u8>,
        limit: usize,
    ) -> io::Result<usize> {
        if dst.len() > limit {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let before = dst.len();
        loop {
            crate::coop::checkpoint().await;
            let remaining = limit - dst.len();
            if remaining == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let bytes = self.fill_buf().await?;
            if bytes.is_empty() {
                return Ok(dst.len() - before);
            }
            let chunk = &bytes[..remaining.min(bytes.len())];
            let (n, found) = scan_record(chunk, delimiter);
            dst.try_reserve(n).map_err(io::Error::other)?;
            append_record(dst, &chunk[..n]);
            self.consume(n)?;
            if found {
                return Ok(dst.len() - before);
            }
        }
    }
}
impl<R: AsyncRead> AsyncBufRead for BufReader<R> {
    async fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.begin == self.end {
            let n = self.source.read(&mut self.bytes).await?;
            self.end = advance(0, self.bytes.len(), n).ok_or(io::ErrorKind::InvalidData)?;
            self.begin = 0;
        }
        Ok(self.buffered())
    }
    fn consume(&mut self, n: usize) -> io::Result<()> {
        self.begin = advance(self.begin, self.end, n).ok_or(io::ErrorKind::InvalidInput)?;
        Ok(())
    }
}
impl<R: AsyncRead> AsyncRead for BufReader<R> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        let bytes = self.fill_buf().await?;
        let n = bytes.len().min(dst.len());
        dst[..n].copy_from_slice(&bytes[..n]);
        self.consume(n)?;
        Ok(n)
    }
}
/// Writes go straight to the source, so a duplex stream stays usable while
/// its reads are buffered. Cancellation follows the source.
impl<S: AsyncRead + AsyncWrite> AsyncWrite for BufReader<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.source.write(src).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.source.flush().await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.source.close_write().await
    }
}
