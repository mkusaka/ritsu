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
    crate::coop::checkpoint().await;
    loop {
        match source.read(dst).await {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                crate::coop::retry_interrupted().await
            }
            Ok(n) if n > dst.len() => return Err(io::ErrorKind::InvalidData.into()),
            result => return result,
        }
    }
}

/// As [read_some], for [AsyncRead::read_append], which holds no memory while a
/// socket has no input. A count above the limit, or one that the vector did not
/// grow by, fails with `InvalidData`. The source is still responsible for
/// preserving the bytes already in the vector.
pub async fn append_some<R: AsyncRead + ?Sized>(
    source: &mut R,
    dst: &mut Vec<u8>,
    limit: usize,
) -> io::Result<usize> {
    crate::coop::checkpoint().await;
    let start = dst.len();
    loop {
        match source.read_append(dst, limit).await {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                if dst.len() != start {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                crate::coop::retry_interrupted().await
            }
            Ok(n) if n > limit || dst.len().checked_sub(start) != Some(n) => {
                return Err(io::ErrorKind::InvalidData.into())
            }
            result => return result,
        }
    }
}

/// Reads or writes a whole slice and remembers how far it got.
///
/// Keep the value outside a timeout or a race. After a drop or an error, call the
/// same method again to go on where it stopped. This is exact for sockets and pipes,
/// where a dropped call transfers nothing. A file can still apply a dropped write.
///
/// ```
/// use ritsu::{channel::pipe, time::timeout, io::Transfer, LocalExecutor};
/// use std::time::Duration;
///
/// let (mut reader, mut writer) = pipe::pipe(8);
/// LocalExecutor::new().run_until(async {
///     let mut message = [0; 4];
///     let mut transfer = Transfer::new(&mut message[..]);
///     writer.write_all(b"ab").await?;
///     let early = timeout(Duration::from_millis(5), transfer.read_exact(&mut reader));
///     assert!(early.await.is_err());
///     assert_eq!(transfer.position(), 2);
///
///     writer.write_all(b"cd").await?;
///     transfer.read_exact(&mut reader).await?;
///     assert_eq!(&message, b"abcd");
///     std::io::Result::Ok(())
/// })?;
/// # std::io::Result::Ok(())
/// ```
pub struct Transfer<B> {
    bytes: B,
    position: usize,
}
impl<B> Transfer<B> {
    /// Start at the beginning of a slice, mutable to read and shared to write.
    pub fn new(bytes: B) -> Self {
        Self { bytes, position: 0 }
    }
    /// Number of bytes that completed calls have transferred.
    pub fn position(&self) -> usize {
        self.position
    }
    /// Return the slice. The bytes behind the position are not transferred.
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
    /// Read until the slice is full. Fails with UnexpectedEof if the source ends
    /// before, and with InvalidData if it reports more bytes than fit. The position
    /// stays valid in every case.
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
    /// Write the rest of the slice. Fails with WriteZero if the sink accepts nothing.
    /// After a drop, only go on if a dropped write of the sink has no effect, as for
    /// sockets. Otherwise bytes can be written twice.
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

/// Copies from a source to a sink through one buffer and can continue after a drop.
///
/// Keep the value outside a timeout or a race. Bytes that were read but not written
/// yet wait in its buffer, see [`pending`](Self::pending), and are lost with it.
pub struct CopyState {
    buffer: super::OwnedBuffer,
    start: usize,
    end: usize,
    total: u64,
    eof: bool,
}

impl CopyState {
    /// Start a copy with this buffer. Fails with InvalidInput if it is empty.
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

    /// Number of bytes that the sink has accepted so far.
    pub fn written(&self) -> u64 {
        self.total
    }

    /// Bytes taken from the source that the sink has not accepted yet.
    pub fn pending(&self) -> &[u8] {
        &self.buffer[self.start..self.end]
    }

    /// Copy until the source ends and return the total. Does not flush or close the
    /// sink.
    ///
    /// Call it again with the same source and sink after an error or a drop. As with
    /// [`Transfer::write_all`], this needs a sink where a dropped write has no effect.
    /// Once finished, further calls return the same total. Fails with FileTooLarge at
    /// `u64::MAX` bytes.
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

    /// Like [`run`](Self::run), but stop once the total reaches `target`, without
    /// reading further. The target counts from the start of the copy, so use the same
    /// one after a drop.
    ///
    /// Fails with UnexpectedEof if the source ends before, and with InvalidInput if
    /// more has been written already.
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
