//! Reads that take memory for the input that arrived, not for the wait.
use std::{cell::RefCell, io};

/// Largest single read of [`append_from`].
const SCRATCH: usize = 16 * 1024;

/// Most memory that [`lend`] offers to one read, and that a thread keeps.
pub const MOST_LENT: usize = 256 * 1024;

thread_local! {
    static BYTES: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Run one nonblocking read into memory that the thread keeps for this, and
/// append what it returned to the vector. Nothing is appended after an error,
/// such as WouldBlock. The read gets at most `limit` bytes and at most 16 KiB.
///
/// Only the reported bytes are copied, and a count beyond the memory is an error.
/// See [`lend`] for how connections are kept apart.
pub fn append_from(
    dst: &mut Vec<u8>,
    limit: usize,
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
) -> io::Result<usize> {
    append_window(dst, limit.min(SCRATCH), read)
}

/// Largest single append offered by native byte streams.
pub(super) const SOCKET_WINDOW: usize = 64 * 1024;

#[inline]
pub(super) fn append_window(
    dst: &mut Vec<u8>,
    limit: usize,
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
) -> io::Result<usize> {
    if limit == 0 {
        return Ok(0);
    }
    lend(limit.min(SOCKET_WINDOW), |space| {
        let count = read(space)?;
        dst.extend_from_slice(space.get(..count).ok_or(io::ErrorKind::InvalidData)?);
        Ok(count)
    })
}

/// Run one nonblocking read with memory of this thread, for adapters that have
/// to copy what arrived. The memory has `len` bytes, but at most [`MOST_LENT`].
///
/// # Isolation
/// Connections of different clients share this memory, so it is zero whenever
/// a read begins. All of it is cleared afterwards, whatever the read reported
/// and also if it failed or panicked. A reader that reports more than it wrote
/// therefore gets zeros, never bytes of another connection.
///
/// The memory is used within this call only. No future can hold it, so a task
/// may continue on another thread.
///
/// # Cost
/// Clearing takes time for each byte offered, not for each byte read. Offer
/// little unless earlier reads were full. A thread keeps its largest offer until
/// it ends, and at least 16 KiB.
pub fn lend<T>(len: usize, read: impl FnOnce(&mut [u8]) -> T) -> T {
    read(Shared::take(len.min(MOST_LENT)).bytes())
}

/// The memory of the thread, zero at first. Taken out while it is used, so that
/// a read which gets here again finds other memory.
struct Shared {
    memory: Vec<u8>,
    offered: usize,
}

impl Shared {
    fn take(offered: usize) -> Self {
        let mut memory = BYTES.try_with(RefCell::take).unwrap_or_default();
        if memory.len() < offered.max(SCRATCH) {
            memory.resize(offered.max(SCRATCH), 0);
        }
        Self { memory, offered }
    }

    fn bytes(&mut self) -> &mut [u8] {
        &mut self.memory[..self.offered]
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.bytes().fill(0);
        // Without the thread's place, at its end, the memory is freed.
        let memory = std::mem::take(&mut self.memory);
        let _ = BYTES.try_with(|place| place.replace(memory));
    }
}

/// The end of a vector that a pending read may write to. Dropping it removes
/// whatever was not kept.
pub(super) struct Space<'a> {
    dst: &'a mut Vec<u8>,
    end: usize,
}

impl<'a> Space<'a> {
    pub fn new(dst: &'a mut Vec<u8>, limit: usize) -> io::Result<Self> {
        let end = dst.len();
        let full = end.checked_add(limit).ok_or(io::ErrorKind::InvalidInput)?;
        dst.try_reserve(limit).map_err(io::Error::other)?;
        dst.resize(full, 0);
        Ok(Self { dst, end })
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        &mut self.dst[self.end..]
    }

    pub fn keep(mut self, count: usize) -> io::Result<usize> {
        if count > self.bytes().len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.end += count;
        Ok(count)
    }
}

impl Drop for Space<'_> {
    fn drop(&mut self) {
        self.dst.truncate(self.end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Report everything as read without writing. Shows what was left.
    #[track_caller]
    fn assert_clean() {
        let mut seen = Vec::new();
        let lie = |space: &mut [u8]| Ok(space.len());
        assert_eq!(append_from(&mut seen, usize::MAX, lie).unwrap(), SCRATCH);
        assert!(seen.iter().all(|&byte| byte == 0), "bytes of another read");
    }

    #[test]
    fn no_read_sees_bytes_of_an_earlier_one() {
        let secret = |result: io::Result<usize>| {
            move |space: &mut [u8]| {
                assert!(space.iter().all(|&byte| byte == 0));
                space.fill(0xA5);
                result
            }
        };
        let mut dst = b"ab".to_vec();
        assert_clean();
        // Less than was written, the end, and exactly what was written.
        for count in [3, 0, 100] {
            dst.truncate(2);
            let read = append_from(&mut dst, 100, secret(Ok(count)));
            assert_eq!(read.unwrap(), count);
            assert_eq!(dst[2..], vec![0xA5; count]);
            assert_clean();
        }
        dst.truncate(2);
        // More than there was room for.
        let wrong = append_from(&mut dst, 100, secret(Ok(101)));
        assert_eq!(wrong.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_clean();
        for kind in [io::ErrorKind::ConnectionReset, io::ErrorKind::WouldBlock] {
            let failed = append_from(&mut dst, usize::MAX, secret(Err(kind.into())));
            assert_eq!(failed.unwrap_err().kind(), kind);
            assert_clean();
        }
        let panics = |space: &mut [u8]| -> io::Result<usize> {
            space.fill(0xA5);
            panic!("in the middle of a read")
        };
        let unwound = std::panic::AssertUnwindSafe(|| append_from(&mut dst, 100, panics));
        assert!(std::panic::catch_unwind(unwound).is_err());
        assert_clean();
        assert_eq!(append_from(&mut dst, 0, |_| panic!()).unwrap(), 0);
        assert_eq!(dst, b"ab");
    }

    #[test]
    fn lent_memory_is_bounded_and_clean_at_every_size() {
        for len in [0, 100, SCRATCH, MOST_LENT, usize::MAX, 100, MOST_LENT] {
            let offered = lend(len, |space| {
                assert!(space.iter().all(|&byte| byte == 0), "bytes of another read");
                space.fill(0xA5);
                space.len()
            });
            assert_eq!(offered, len.min(MOST_LENT));
        }
        let kept = BYTES.with_borrow(Vec::len);
        assert_eq!(kept, MOST_LENT);
        assert_clean();
    }

    #[test]
    fn a_read_may_append_as_well() {
        let (mut outer, mut inner) = (Vec::new(), Vec::new());
        let nested = |space: &mut [u8]| {
            space[0] = 1;
            append_from(&mut inner, 1, |space| {
                space[0] = 2;
                Ok(1)
            })
        };
        assert_eq!(append_from(&mut outer, 1, nested).unwrap(), 1);
        assert_eq!((outer, inner), (vec![1], vec![2]));
        assert_clean();
    }

    #[test]
    fn dropped_space_restores_the_vector() {
        let mut dst = vec![1];
        Space::new(&mut dst, 9).unwrap().bytes().fill(2);
        assert_eq!(dst, [1]);
        let mut space = Space::new(&mut dst, 9).unwrap();
        space.bytes()[0] = 3;
        assert_eq!(space.keep(1).unwrap(), 1);
        assert!(Space::new(&mut dst, 2).unwrap().keep(3).is_err());
        assert_eq!(dst, [1, 3]);
    }
}
