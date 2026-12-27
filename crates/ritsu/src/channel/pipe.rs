//! Fixed-capacity single-reader, single-writer byte stream. Reads and
//! writes can stop at the ring boundary. Dropping a pending operation
//! leaves all bytes untouched. Dropping the writer allows buffered data
//! to drain before EOF. Dropping the reader signals a broken pipe.
use crate::io::{AsyncRead, AsyncWrite, Transfer};
use crate::primitives::{retire_committed, wake_committed};
use std::{
    future::poll_fn,
    io,
    sync::{Arc, Mutex},
    task::{Poll, Waker},
};
use verus_async::waiter::{claim, register};

include!("pipe_steps.rs");
macro_rules! run {
    ($($i:item)*)=>{$($i)*};
}
pipe_steps!(run);

struct Ring {
    bytes: Box<[u8]>,
    head: usize,
    used: usize,
    closed: bool,
    observers: [Option<Waker>; 2],
}

struct Half<const WRITE: bool>(Arc<Mutex<Ring>>);
/// The reading half. Reads wait for data and return zero at EOF, after the
/// writer is dropped or closed and the buffer drained. Dropping it discards unread bytes.
pub struct Reader(Half<false>);
/// The writing half. Writes wait for space and may accept only a prefix. They
/// fail with `BrokenPipe` after the reader is dropped or `close_write`.
pub struct Writer(Half<true>);

/// Create a pipe with exactly the specified byte capacity.
/// Panics if the capacity is zero.
pub fn pipe(capacity: usize) -> (Reader, Writer) {
    assert!(capacity > 0, "pipe capacity must be positive");
    let ring = Arc::new(Mutex::new(Ring {
        bytes: vec![0; capacity].into_boxed_slice(),
        head: 0,
        used: 0,
        closed: false,
        observers: [None, None],
    }));
    (Reader(Half(ring.clone())), Writer(Half(ring)))
}

impl<const WRITE: bool> Half<WRITE> {
    fn close(&self) {
        let mut ring = self.0.lock().unwrap();
        ring.closed = true;
        let peer = claim(&mut ring.observers[usize::from(!WRITE)]);
        let own = claim(&mut ring.observers[usize::from(WRITE)]);
        drop(ring);
        if let Some(peer) = peer {
            wake_committed(peer);
        }
        retire_committed(own);
    }
}
impl<const WRITE: bool> Drop for Half<WRITE> {
    fn drop(&mut self) {
        self.close();
    }
}

struct Wait<'a, const WRITE: bool> {
    half: &'a mut Half<WRITE>,
    active: bool,
}
impl<const WRITE: bool> Drop for Wait<'_, WRITE> {
    fn drop(&mut self) {
        if self.active {
            let old = claim(&mut self.half.0.lock().unwrap().observers[usize::from(WRITE)]);
            crate::primitives::retire_observer(old);
        }
    }
}
impl<const WRITE: bool> Half<WRITE> {
    async fn transfer(
        &mut self,
        request: usize,
        mut copy: impl FnMut(&mut [u8]),
    ) -> io::Result<usize> {
        crate::coop::checkpoint().await;
        let mut wait = Wait {
            half: self,
            active: false,
        };
        poll_fn(|cx| {
            let next = cx.waker().clone();
            let mut ring = wait.half.0.lock().unwrap();
            let Ring {
                bytes,
                head,
                used,
                closed,
                observers,
            } = &mut *ring;
            let idx = usize::from(WRITE);
            let step = prefix(bytes.len(), head, used, WRITE, *closed, request);
            if step == Step::Wait {
                wait.active = true;
                let old = register(&mut observers[idx], next);
                drop(ring);
                crate::primitives::retire_observer(old);
                return Poll::Pending;
            }
            let old = claim(&mut observers[idx]);
            wait.active = false;
            let mut peer = None;
            let result = match step {
                Step::Closed if WRITE => Err(io::ErrorKind::BrokenPipe.into()),
                Step::Closed => Ok(0),
                Step::Prefix(start, n) => {
                    if n != 0 {
                        copy(&mut bytes[start..start + n]);
                        peer = claim(&mut observers[1 - idx]);
                    }
                    Ok(n)
                }
                Step::Wait => unreachable!(),
            };
            drop(ring);
            if let Some(peer) = peer {
                wake_committed(peer);
            }
            retire_committed(old);
            retire_committed(Some(next));
            Poll::Ready(result)
        })
        .await
    }
}

impl AsyncRead for Reader {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.0
            .transfer(dst.len(), |part| dst[..part.len()].copy_from_slice(part))
            .await
    }
}
impl AsyncWrite for Writer {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.0
            .transfer(src.len(), |part| part.copy_from_slice(&src[..part.len()]))
            .await
    }
    /// The reader drains buffered bytes and then sees EOF, as after dropping
    /// the writer. Succeeds if the reader is already gone.
    async fn close_write(&mut self) -> io::Result<()> {
        self.0.close();
        Ok(())
    }
}
impl Reader {
    /// Interrupted operations can consume a prefix. Use Transfer to track it.
    pub async fn read_exact(&mut self, dst: &mut [u8]) -> io::Result<()> {
        Transfer::new(dst).read_exact(self).await
    }
}
impl Writer {
    /// Interrupted operations can write a prefix. Use Transfer to track it.
    pub async fn write_all(&mut self, src: &[u8]) -> io::Result<()> {
        Transfer::new(src).write_all(self).await
    }
}
