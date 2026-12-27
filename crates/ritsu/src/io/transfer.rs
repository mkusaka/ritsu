//! Exact transfers retain confirmed progress in a caller-owned cursor.
use super::{AsyncRead, AsyncWrite};
use std::io;
include!("cursor.rs");
include!("transfer_steps.rs");
macro_rules! items { ($($i:item)*)=>{ $($i)* }; }
cursor_steps!(items);
transfer_steps!(items);

/// Read a prefix, repeating interrupted calls. Zero on a nonempty buffer means
/// EOF. A source that reports more bytes than fit fails with `InvalidData`, so
/// the count is always a valid length. Dropping the future loses no bytes if the
/// source's own [read](AsyncRead::read) loses none.
pub async fn read_some<R: AsyncRead + ?Sized>(source: &mut R, dst: &mut [u8]) -> io::Result<usize> {
    loop {
        crate::coop::checkpoint().await;
        match source.read(dst).await {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Ok(n) if n > dst.len() => return Err(io::ErrorKind::InvalidData.into()),
            result => return result,
        }
    }
}

/// As [read_some], for [AsyncRead::read_append], which holds no memory while a
/// socket has no input.
pub async fn append_some<R: AsyncRead + ?Sized>(
    source: &mut R,
    dst: &mut Vec<u8>,
    limit: usize,
) -> io::Result<usize> {
    loop {
        crate::coop::checkpoint().await;
        match source.read_append(dst, limit).await {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

/// The prefix contains exactly the bytes reported by completed operations.
/// A cancelled underlying operation may have unreported side effects.
pub struct Transfer<B> {
    bytes: B,
    position: usize,
}
impl<B> Transfer<B> {
    pub fn new(bytes: B) -> Self {
        Self { bytes, position: 0 }
    }
    pub fn position(&self) -> usize {
        self.position
    }
    pub fn into_inner(self) -> B {
        self.bytes
    }
    fn record(&mut self, len: usize, count: usize, zero: io::ErrorKind) -> io::Result<()> {
        if count == 0 {
            return Err(zero.into());
        }
        if !commit_count(&mut self.position, len, count) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}

impl Transfer<&mut [u8]> {
    /// Fill the remaining suffix. EOF preserves any initialized prefix.
    pub async fn read_exact<R: AsyncRead + ?Sized>(&mut self, source: &mut R) -> io::Result<()> {
        while self.position < self.bytes.len() {
            crate::coop::checkpoint().await;
            match source.read(&mut self.bytes[self.position..]).await {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => self.record(self.bytes.len(), result?, io::ErrorKind::UnexpectedEof)?,
            }
        }
        Ok(())
    }
}

impl Transfer<&[u8]> {
    /// Write the remaining suffix. Only resume after cancellation when
    /// pending writes on this sink cannot have unreported side effects.
    pub async fn write_all<W: AsyncWrite + ?Sized>(&mut self, sink: &mut W) -> io::Result<()> {
        while self.position < self.bytes.len() {
            crate::coop::checkpoint().await;
            match sink.write(&self.bytes[self.position..]).await {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => self.record(self.bytes.len(), result?, io::ErrorKind::WriteZero)?,
            }
        }
        Ok(())
    }
}

include!("copy_steps.rs");
copy_steps!(items);

/// A resumable, single-buffer stream copy. Keep this value across cancellation.
/// The remaining bytes stay in the pool loan until written or dropped.
pub struct CopyState {
    buffer: super::OwnedBuffer,
    start: usize,
    end: usize,
    total: u64,
    eof: bool,
}

impl CopyState {
    /// An empty loan cannot distinguish EOF from an empty read.
    pub fn new(buffer: super::OwnedBuffer) -> io::Result<Self> {
        if buffer.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            buffer,
            start: 0,
            end: 0,
            total: 0,
            eof: false,
        })
    }

    /// Number of bytes confirmed by the sink.
    pub fn written(&self) -> u64 {
        self.total
    }

    /// Bytes already consumed from the source and awaiting a confirmed write.
    pub fn pending(&self) -> &[u8] {
        &self.buffer[self.start..self.end]
    }

    /// Continue until EOF without flushing or closing the sink. Retry only
    /// with endpoints whose cancelled calls have no unreported effects.
    /// A completed copy is idempotent. At u64::MAX written bytes, a
    /// further read is refused before consuming more input.
    pub async fn run<R: AsyncRead + ?Sized, W: AsyncWrite + ?Sized>(
        &mut self,
        source: &mut R,
        sink: &mut W,
    ) -> io::Result<u64> {
        let total = self.pump(source, sink, u64::MAX).await?;
        if !self.eof {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        Ok(total)
    }

    /// Copy through an absolute byte position, without reading past it.
    /// Reuse the same target after cancellation. A smaller target than
    /// the confirmed position is invalid. Any previously buffered bytes
    /// beyond the target remain pending. Early EOF preserves progress
    /// and returns UnexpectedEof. As with run, resumption requires
    /// endpoints without unreported cancellation side effects.
    pub async fn run_to<R: AsyncRead + ?Sized, W: AsyncWrite + ?Sized>(
        &mut self,
        source: &mut R,
        sink: &mut W,
        target: u64,
    ) -> io::Result<u64> {
        if target < self.total {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let total = self.pump(source, sink, target).await?;
        if total != target {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(total)
    }

    async fn pump<R: AsyncRead + ?Sized, W: AsyncWrite + ?Sized>(
        &mut self,
        source: &mut R,
        sink: &mut W,
        target: u64,
    ) -> io::Result<u64> {
        let buffer: &mut [u8] = &mut self.buffer;
        // Only the suffix from a previous call may cross this target.
        let mut boundary = write_boundary(self.start, self.end, self.total, target);
        while !self.eof && self.total < target {
            std::future::poll_fn(crate::coop::poll_checkpoint).await;
            if self.start == self.end {
                let size = room(buffer.len(), self.total, target);
                let n = match source.read(&mut buffer[..size]).await {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                self.end = advance(0, size, n).ok_or(io::ErrorKind::InvalidData)?;
                boundary = self.end;
                self.start = 0;
                self.eof = n == 0;
            } else {
                let n = match sink.write(&buffer[self.start..boundary]).await {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                if n == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                if !commit_write(&mut self.start, boundary, &mut self.total, n) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
        }
        Ok(self.total)
    }
}
