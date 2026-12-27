//! Reads that take memory for the input that arrived, not for the wait.
use std::{cell::RefCell, io};

/// Largest single read through the memory of a thread.
const SCRATCH: usize = 16 * 1024;

thread_local! {
    static BYTES: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Run one nonblocking read into memory that the thread keeps for this, and
/// append what it returned to the vector. Nothing is appended after an error,
/// such as WouldBlock. The read gets at most `limit` bytes and at most 16 KiB.
///
/// The memory is cleared afterwards, so the bytes of one peer are gone before
/// another one is served.
pub fn append_from(
    dst: &mut Vec<u8>,
    limit: usize,
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
) -> io::Result<usize> {
    if limit == 0 {
        return Ok(0);
    }
    // Taken out, so that a read which gets here again finds other memory.
    let mut scratch = BYTES.take();
    scratch.resize(SCRATCH, 0);
    let space = &mut scratch[..limit.min(SCRATCH)];
    let result = read(space).and_then(|count| {
        let bytes = space.get(..count).ok_or(io::ErrorKind::InvalidData)?;
        dst.extend_from_slice(bytes);
        Ok(count)
    });
    match result {
        Ok(count) => space[..count].fill(0),
        // An attempt that found nothing wrote nothing. Others are rare.
        Err(ref error) if error.kind() == io::ErrorKind::WouldBlock => (),
        Err(_) => space.fill(0),
    }
    BYTES.set(scratch);
    result
}

/// The end of a vector that a pending read may write to. Dropping it removes
/// whatever was not kept.
pub(super) struct Space<'a> {
    dst: &'a mut Vec<u8>,
    end: usize,
}

impl<'a> Space<'a> {
    pub fn new(dst: &'a mut Vec<u8>, limit: usize) -> Self {
        let end = dst.len();
        dst.resize(end + limit, 0);
        Self { dst, end }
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

    #[test]
    fn only_the_returned_bytes_are_appended_and_the_memory_is_cleared() {
        let mut dst = b"ab".to_vec();
        let secret = |space: &mut [u8]| {
            space[..3].copy_from_slice(b"cde");
            Ok(3)
        };
        assert_eq!(append_from(&mut dst, 5, secret).unwrap(), 3);
        assert_eq!(dst, b"abcde");
        for limit in [1, 7, usize::MAX] {
            let look = |space: &mut [u8]| {
                assert_eq!(space.len(), limit.min(SCRATCH));
                assert!(space.iter().all(|&byte| byte == 0));
                Ok(0)
            };
            assert_eq!(append_from(&mut dst, limit, look).unwrap(), 0);
        }
        assert_eq!(append_from(&mut dst, 0, |_| panic!()).unwrap(), 0);
        let failed = append_from(&mut dst, 9, |space| {
            space.fill(1);
            Err(io::ErrorKind::ConnectionReset.into())
        });
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::ConnectionReset);
        let wrong = append_from(&mut dst, 9, |space| Ok(space.len() + 1));
        assert_eq!(wrong.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(dst, b"abcde");
        append_from(&mut dst, 9, |space| {
            assert!(space.iter().all(|&byte| byte == 0));
            Ok(0)
        })
        .unwrap();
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
    }

    #[test]
    fn dropped_space_restores_the_vector() {
        let mut dst = vec![1];
        Space::new(&mut dst, 9).bytes().fill(2);
        assert_eq!(dst, [1]);
        let mut space = Space::new(&mut dst, 9);
        space.bytes()[0] = 3;
        assert_eq!(space.keep(1).unwrap(), 1);
        assert!(Space::new(&mut dst, 2).keep(3).is_err());
        assert_eq!(dst, [1, 3]);
    }
}
