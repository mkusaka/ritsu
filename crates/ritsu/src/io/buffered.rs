//! Reading ahead into a buffer.
use super::{AsyncRead, AsyncWrite};
use std::{future::Future, io};
include!("cursor.rs");
macro_rules! rust_items {($($i:item)*)=>{$($i)*};}
cursor_steps!(rust_items);
include!("delimiter_steps.rs");
delimiter_steps!(rust_items);

/// A source that shows its buffered bytes before they are consumed.
pub trait AsyncBufRead: AsyncRead {
    /// Return the buffered bytes, after reading once if there are none. Empty means the
    /// end. The same bytes come back until they are [consumed](Self::consume).
    /// Dropping the future loses no bytes if the source loses none.
    fn fill_buf(&mut self) -> impl Future<Output = io::Result<&[u8]>> + Send + '_;
    /// Remove this many bytes from the front of the buffer. Fails with InvalidInput and
    /// removes nothing if fewer are buffered.
    fn consume(&mut self, length: usize) -> io::Result<()>;
}

/// Reads from a source in larger pieces and keeps the rest for later calls.
///
/// This saves system calls for small reads and finds the end of lines. Writes go
/// straight to the source, so a socket stays usable in both directions.
///
/// ```
/// use ritsu::{channel::pipe, io::BufReader, LocalExecutor};
///
/// let (reader, mut writer) = pipe::pipe(64);
/// LocalExecutor::new().run_until(async {
///     writer.write_all(b"first\nsecond").await?;
///     drop(writer);
///     let mut lines = BufReader::with_capacity(1024, reader)?;
///     // The limit protects against an endless line.
///     let mut line = Vec::new();
///     lines.read_until(b'\n', &mut line, 80).await?;
///     assert_eq!(line, b"first\n");
///     line.clear();
///     lines.read_until(b'\n', &mut line, 80).await?;
///     assert_eq!(line, b"second");
///     std::io::Result::Ok(())
/// })?;
/// # std::io::Result::Ok(())
/// ```
pub struct BufReader<R> {
    source: R,
    bytes: Vec<u8>,
    begin: usize,
    end: usize,
}
impl<R: AsyncRead> BufReader<R> {
    /// Wrap a source with a buffer of this size. Zero returns `InvalidInput`.
    /// Failure to reserve the buffer returns `Other`.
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
    /// The bytes that were read ahead and not consumed. Never reads.
    pub fn buffered(&self) -> &[u8] {
        &self.bytes[self.begin..self.end]
    }
    /// Return the source and the bytes that were read ahead. They come before anything
    /// that is still in the source.
    pub fn into_parts(mut self) -> (R, Vec<u8>) {
        self.bytes.copy_within(self.begin..self.end, 0);
        self.bytes.truncate(self.end - self.begin);
        (self.source, self.bytes)
    }
    /// Append bytes up to and including the delimiter, or up to the end of the source.
    /// Returns the number appended, which is zero at the end.
    ///
    /// `limit` bounds the length of `dst`, with what it already holds. Once it is
    /// reached without a delimiter, this fails with InvalidData, even if the source
    /// ends right there. It fails with InvalidInput if `dst` is longer already.
    ///
    /// After an error or a drop, `dst` keeps what was appended and the next byte is
    /// still unread. Call again with the same `dst` to continue.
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
    async fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> io::Result<usize> {
        if limit == 0 {
            return Ok(0);
        }
        let bytes = self.fill_buf().await?;
        let n = bytes.len().min(limit);
        dst.try_reserve(n).map_err(io::Error::other)?;
        dst.extend_from_slice(&bytes[..n]);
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
    async fn write_vectored<'a>(&'a mut self, parts: &'a [io::IoSlice<'a>]) -> io::Result<usize> {
        self.source.write_vectored(parts).await
    }
    fn is_write_vectored(&self) -> bool {
        self.source.is_write_vectored()
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.source.flush().await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.source.close_write().await
    }
}
