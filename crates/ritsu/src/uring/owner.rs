//! One SQ and CQ owner. No SQPOLL, multishot or CQE skip.
use super::*;
use io_uring::{opcode, types, IoUring};
use std::{mem::ManuallyDrop, os::fd::AsRawFd};
include!("../ring_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
ring_steps!(rust_items);

// Unknown kernel ownership on fatal error or unwind must never lead
// to early reuse. Only the file and bytes are retained on that path.
pub(super) struct Flight {
    data: ManuallyDrop<(File, Vec<u8>)>,
    reply: Reply<Completion>,
    offset: u64,
    write: bool,
    token: u64,
}
impl Request {
    pub(super) fn prepare(self, token: u64) -> Option<Flight> {
        let Self {
            kind,
            file,
            offset,
            buffer,
            reply,
        } = self;
        let (buffer, write) = match route_buffer(reply.start(), matches!(kind, Kind::Write), buffer)
        {
            Transfer::Cancelled(buffer) => {
                drop(file);
                reply.complete(Completion {
                    buffer,
                    result: Err(io::ErrorKind::Interrupted.into()),
                });
                return None;
            }
            Transfer::Empty(buffer) => {
                drop(file);
                reply.complete(Completion {
                    buffer,
                    result: Ok(0),
                });
                return None;
            }
            Transfer::Read(buffer, _) => (buffer, false),
            Transfer::Write(buffer) => (buffer, true),
        };
        Some(Flight {
            data: ManuallyDrop::new((file, buffer)),
            reply,
            offset,
            write,
            token,
        })
    }
}
impl Flight {
    #[allow(unsafe_code)]
    fn publish(&mut self, ring: &mut IoUring) -> io::Result<()> {
        let (file, bytes) = &mut *self.data;
        let fd = types::Fd(file.as_raw_fd());
        let len = u32::try_from(bytes.len()).unwrap();
        let entry = if self.write {
            opcode::Write::new(fd, bytes.as_ptr(), len)
                .offset(self.offset)
                .build()
        } else {
            opcode::Read::new(fd, bytes.as_mut_ptr(), len)
                .offset(self.offset)
                .build()
        }
        .user_data(self.token);
        // SAFETY: one single-shot operation over initialized bytes. The
        // batch retains the file and Vec without accessing its allocation
        // until the matching final CQE. Interrupted submissions keep the
        // same SQ. Fatal loss deliberately leaks kernel-visible storage.
        // Only drive publishes, once per slot before any CQ processing.
        unsafe { ring.submission().push(&entry) }
            .map_err(|_| io::Error::other("ring capacity invariant"))
    }
    fn finish(self, result: io::Result<usize>) {
        let (file, buffer) = ManuallyDrop::into_inner(self.data);
        drop(file);
        let (buffer, result) = checked_buffer(buffer, result, io::ErrorKind::InvalidData.into());
        self.reply.complete(Completion { result, buffer });
    }
}
fn complete(batch: &mut [Option<Flight>], token: u64, rc: i32) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid or duplicate CQE");
    let id = usize::try_from(token).map_err(|_| invalid())?;
    let slot = batch.get_mut(id).ok_or_else(invalid)?;
    let expected = slot.as_ref().ok_or_else(invalid)?.token;
    let flight = claim_completion(slot, expected, token).ok_or_else(invalid)?;
    let result = if rc < 0 {
        Err(io::Error::from_raw_os_error(rc.saturating_neg()))
    } else {
        Ok(rc as usize)
    };
    flight.finish(result);
    Ok(())
}
pub(super) fn drive(
    mut ring: IoUring,
    inbox: Arc<Inbox<Request>>,
    capacity: usize,
) -> io::Result<()> {
    let mut batch = Vec::with_capacity(capacity);
    while let Ok(first) = inbox.recv_blocking() {
        batch.clear();
        for request in std::iter::once(first)
            .chain(std::iter::from_fn(|| inbox.try_recv().ok()))
            .take(capacity)
        {
            if let Some(flight) = request.prepare(batch.len() as u64) {
                batch.push(Some(flight));
            }
        }
        for slot in &mut batch {
            if let Err(err) = slot.as_mut().unwrap().publish(&mut ring) {
                // SQ full means this particular entry was never published.
                slot.take().unwrap().finish(Err(err));
                return Err(io::Error::other("submission failed"));
            }
        }
        let mut outstanding = batch.len();
        while outstanding != 0 {
            match ring.submit_and_wait(1) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
            for cqe in ring.completion() {
                complete(&mut batch, cqe.user_data(), cqe.result())?;
                outstanding -= 1;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalExecutor;
    #[test]
    fn reordered_completion_returns_each_buffer_once() {
        let (handle, rx) = Handle::pair(2);
        let mut jobs = vec![];
        let mut ops = vec![];
        for id in 0..2 {
            let bytes = vec![id as u8; 4];
            let address = bytes.as_ptr();
            let op = handle
                .read_at(File::open("/dev/null").unwrap(), bytes, 0)
                .unwrap();
            jobs.push(rx.try_recv().unwrap().prepare(id));
            ops.push((op, address));
        }
        assert!(complete(&mut jobs, 9, 0).is_err());
        complete(&mut jobs, 1, -5).unwrap();
        assert!(complete(&mut jobs, 1, 1).is_err());
        complete(&mut jobs, 0, 5).unwrap();
        let ex = LocalExecutor::new();
        for (i, (op, address)) in ops.into_iter().enumerate() {
            let out = ex.run_until(op).unwrap();
            assert_eq!(address, out.buffer.as_ptr());
            assert_eq!(out.buffer, vec![i as u8; 4]);
            let e = out.result.unwrap_err();
            if i == 0 {
                assert_eq!(e.kind(), io::ErrorKind::InvalidData);
            } else {
                assert_eq!(e.raw_os_error(), Some(5));
            }
        }
        assert_eq!(handle.permits.available_permits(), 2);
    }
}
