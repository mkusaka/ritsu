//! A stream of bytes with one reader and one writer, within this process.
//!
//! The buffer has a fixed size, so a fast writer waits for the reader. Both ends
//! implement the traits of [`crate::io`], which makes a pipe useful in tests of code
//! that expects a socket. Dropping a pending read or write transfers nothing.
//!
//! ```
//! use ritsu::{channel::pipe, future::join, io::AsyncRead, LocalExecutor};
//!
//! let (mut reader, mut writer) = pipe::pipe(2);
//! LocalExecutor::new().run_until(async {
//!     let send = async move {
//!         // Longer than the buffer, so this waits for the reader.
//!         writer.write_all(b"hello").await
//!         // Dropping the writer ends the stream.
//!     };
//!     let mut text = [0; 5];
//!     let (sent, received) = join(send, reader.read_exact(&mut text)).await;
//!     sent?;
//!     received?;
//!     assert_eq!(&text, b"hello");
//!     assert_eq!(reader.read(&mut text).await?, 0);
//!     std::io::Result::Ok(())
//! })?;
//! # std::io::Result::Ok(())
//! ```
use crate::io::{AsyncRead, AsyncWrite, Transfer};
use crate::primitives::{retire_committed, wake_committed};
use crate::sys::sync::Mutex;
use std::{
    future::poll_fn,
    io,
    sync::Arc,
    task::{Poll, Waker},
};
use verus_async::waiter::{claim, register};

include!("pipe_steps.rs");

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

/// Create a pipe that holds at most `capacity` bytes. They are allocated here.
///
/// # Panics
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
            let cap = bytes.len();
            let exhausted = crate::coop::exhausted();
            let step = prefix(cap, head, used, WRITE, *closed, request, exhausted);
            if step == Step::Wait {
                wait.active = true;
                let old = register(&mut observers[idx], next);
                drop(ring);
                crate::primitives::retire_observer(old);
                return Poll::Pending;
            }
            let old = claim(&mut observers[idx]);
            wait.active = false;
            if step == Step::Yield {
                drop(ring);
                retire_committed(old);
                retire_committed(Some(next));
                return crate::coop::defer(cx);
            }
            crate::coop::spend();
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
                Step::Wait | Step::Yield => unreachable!(),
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
    /// Read until the slice is full. Fails with UnexpectedEof if the stream ends before.
    /// Use [`Transfer`] to keep the progress after a drop.
    pub async fn read_exact(&mut self, dst: &mut [u8]) -> io::Result<()> {
        Transfer::new(dst).read_exact(self).await
    }
}
impl Writer {
    /// Write the whole slice. Fails with BrokenPipe once the reader is gone. Use
    /// [`Transfer`] to keep the progress after a drop.
    pub async fn write_all(&mut self, src: &[u8]) -> io::Result<()> {
        Transfer::new(src).write_all(self).await
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::coop;
    use std::{
        future::Future,
        pin::Pin,
        task::{Context, Waker},
    };

    fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    fn deferred<F: Future>(future: Pin<&mut F>) {
        coop::scoped(|| {
            for _ in 0..coop::DEFAULT_BUDGET {
                coop::spend();
            }
            assert!(poll(future).is_pending());
        });
    }

    #[test]
    fn deferred_empty_read_retires_stale_observer_outside_ring() {
        use std::{sync::mpsc, task::Wake};
        struct Probe(Arc<Mutex<Ring>>, mpsc::Sender<bool>);
        impl Wake for Probe {
            fn wake(self: Arc<Self>) {
                // Only retirement is expected on the deferred path.
                let _ = self.1.send(false);
            }
        }
        impl Drop for Probe {
            fn drop(&mut self) {
                let _ = self.1.send(self.0.try_lock().is_ok());
            }
        }
        let (mut reader, _writer) = pipe(1);
        let Half(ring) = &reader.0;
        let (tx, rx) = mpsc::channel();
        // Model a forgotten pending read without leaking its future. A zero-length
        // request bypasses Wait even though no writer has claimed this observer.
        let probe = Arc::new(Probe(ring.clone(), tx));
        ring.lock().unwrap().observers[0] = Some(Waker::from(probe));
        deferred(std::pin::pin!(reader.read(&mut [])));
        assert!(rx.try_recv().unwrap());
    }

    #[test]
    fn cancellation_after_a_deferred_read_preserves_the_byte() {
        let (mut reader, mut writer) = pipe(1);
        let mut dst = [0];
        {
            let mut read = std::pin::pin!(reader.read(&mut dst));
            assert!(poll(read.as_mut()).is_pending());
            let result = poll(std::pin::pin!(writer.write(&[7])));
            assert!(matches!(result, Poll::Ready(Ok(1))));
            deferred(read.as_mut());
        }
        assert_eq!(dst, [0]);
        let result = poll(std::pin::pin!(reader.read(&mut dst)));
        assert!(matches!(result, Poll::Ready(Ok(1))));
        assert_eq!(dst, [7]);
    }

    #[test]
    fn cancellation_after_a_deferred_write_leaves_the_ring_empty() {
        let (mut reader, mut writer) = pipe(1);
        let result = poll(std::pin::pin!(writer.write(&[1])));
        assert!(matches!(result, Poll::Ready(Ok(1))));
        {
            let mut write = std::pin::pin!(writer.write(&[2]));
            assert!(poll(write.as_mut()).is_pending());
            let mut dst = [0];
            let result = poll(std::pin::pin!(reader.read(&mut dst)));
            assert!(matches!(result, Poll::Ready(Ok(1))));
            assert_eq!(dst, [1]);
            deferred(write.as_mut());
        }
        let mut dst = [0];
        assert!(poll(std::pin::pin!(reader.read(&mut dst))).is_pending());
    }
}
