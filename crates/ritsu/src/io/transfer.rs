//! Exact transfers retain confirmed progress in a caller-owned cursor.
use super::{AsyncRead, AsyncWrite};
use std::io;
include!("cursor.rs");
include!("transfer_steps.rs");
macro_rules! items { ($($i:item)*)=>{ $($i)* }; }
cursor_steps!(items);
transfer_steps!(items);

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
