//! Shared helpers. Not every test binary uses all of them.
#![allow(dead_code)]

/// Deterministic xorshift generator, so failures reproduce from a seed.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }
    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
    pub fn text(&mut self, chars: usize) -> String {
        const SET: [char; 8] = [
            'a',
            'z',
            '\u{0}',
            '\u{7f}',
            '\u{e9}',
            '\u{800}',
            '\u{20ac}',
            '\u{1f600}',
        ];
        (0..chars).map(|_| SET[self.below(SET.len())]).collect()
    }
}

use ritsu::io::{AsyncRead, AsyncWrite};
use std::{
    collections::VecDeque,
    future::{poll_fn, Future},
    io,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
    time::Duration,
};

#[derive(Default)]
struct Channel {
    data: VecDeque<u8>,
    capacity: usize,
    closed: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

impl Channel {
    fn wake(&mut self) -> [Option<Waker>; 2] {
        [self.reader.take(), self.writer.take()]
    }
}

fn wake(wakers: [Option<Waker>; 2]) {
    wakers.into_iter().flatten().for_each(Waker::wake);
}

/// Shape of a scripted pipe.
#[derive(Clone, Copy)]
pub struct Shape {
    /// Bytes in flight per direction.
    pub capacity: usize,
    /// Most bytes moved by one operation.
    pub step: usize,
    /// Suspend every other attempt. The state is in the stream, not in the
    /// future, so callers that drop futures still get through.
    pub stutter: bool,
}

pub const TINY: Shape = Shape {
    capacity: 1,
    step: 1,
    stutter: true,
};
pub const WIDE: Shape = Shape {
    capacity: 1 << 20,
    step: 1 << 20,
    stutter: false,
};

pub struct ReadEnd {
    channel: Arc<Mutex<Channel>>,
    shape: Shape,
    suspend: bool,
}
pub struct WriteEnd {
    channel: Arc<Mutex<Channel>>,
    shape: Shape,
    suspend: bool,
}
/// One end of an in-memory duplex stream. Dropping it closes both directions.
pub struct End {
    pub reader: ReadEnd,
    pub writer: WriteEnd,
}

pub fn pipe(shape: Shape) -> (End, End) {
    let channel = || {
        Arc::new(Mutex::new(Channel {
            capacity: shape.capacity,
            ..Default::default()
        }))
    };
    let (a, b) = (channel(), channel());
    let end = |rx: &Arc<Mutex<Channel>>, tx: &Arc<Mutex<Channel>>| End {
        reader: ReadEnd {
            channel: rx.clone(),
            shape,
            suspend: false,
        },
        writer: WriteEnd {
            channel: tx.clone(),
            shape,
            suspend: false,
        },
    };
    (end(&a, &b), end(&b, &a))
}

impl End {
    pub fn split(self) -> (ReadEnd, WriteEnd) {
        (self.reader, self.writer)
    }
}

impl WriteEnd {
    /// The other side sees EOF.
    pub fn finish(&self) {
        close(&self.channel);
    }
}

fn close(channel: &Mutex<Channel>) {
    let wakers = {
        let mut channel = channel.lock().unwrap();
        channel.closed = true;
        channel.wake()
    };
    wake(wakers);
}
impl Drop for ReadEnd {
    fn drop(&mut self) {
        close(&self.channel);
    }
}
impl Drop for WriteEnd {
    fn drop(&mut self) {
        close(&self.channel);
    }
}

fn stutter(shape: Shape, suspend: &mut bool, cx: &mut Context<'_>) -> bool {
    *suspend = shape.stutter && !*suspend;
    if *suspend {
        cx.waker().wake_by_ref();
    }
    *suspend
}

impl AsyncRead for ReadEnd {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        // Like a socket, spend cooperative budget before the attempt.
        ritsu::coop::checkpoint().await;
        poll_fn(|cx| {
            if stutter(self.shape, &mut self.suspend, cx) {
                return Poll::Pending;
            }
            let mut channel = self.channel.lock().unwrap();
            let count = dst.len().min(self.shape.step).min(channel.data.len());
            if count == 0 && !channel.closed {
                channel.reader = Some(cx.waker().clone());
                return Poll::Pending;
            }
            for (byte, value) in dst.iter_mut().zip(channel.data.drain(..count)) {
                *byte = value;
            }
            let wakers = channel.wake();
            drop(channel);
            wake(wakers);
            Poll::Ready(Ok(count))
        })
        .await
    }
}

impl AsyncWrite for WriteEnd {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        // Like a socket, spend cooperative budget before the attempt.
        ritsu::coop::checkpoint().await;
        poll_fn(|cx| {
            if stutter(self.shape, &mut self.suspend, cx) {
                return Poll::Pending;
            }
            let mut channel = self.channel.lock().unwrap();
            if channel.closed {
                return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
            }
            let room = channel.capacity - channel.data.len();
            let count = src.len().min(self.shape.step).min(room);
            if count == 0 {
                channel.writer = Some(cx.waker().clone());
                return Poll::Pending;
            }
            channel.data.extend(&src[..count]);
            let wakers = channel.wake();
            drop(channel);
            wake(wakers);
            Poll::Ready(Ok(count))
        })
        .await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        poll_fn(|cx| {
            if stutter(self.shape, &mut self.suspend, cx) {
                return Poll::Pending;
            }
            close(&self.channel);
            Poll::Ready(Ok(()))
        })
        .await
    }
}

impl AsyncRead for End {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.reader.read(dst).await
    }
}
impl AsyncWrite for End {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.writer.write(src).await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.writer.close_write().await
    }
}

/// Run a test body with a generous bound on hangs.
pub fn run<F: Future>(body: F) -> F::Output {
    ritsu::LocalExecutor::new()
        .run_until(ritsu::time::timeout(
            Duration::from_secs(60),
            Box::pin(body),
        ))
        .expect("test timed out")
}

/// Poll a future at most `polls` times, then drop it.
pub async fn poll_times<F: Future>(polls: usize, future: F) -> Option<F::Output> {
    // Nested futures store moved values twice. Boxing keeps test stacks small.
    let mut future = Box::pin(future);
    let mut left = polls;
    poll_fn(|cx| {
        if left == 0 {
            return Poll::Ready(None);
        }
        left -= 1;
        // Continue without an event, so that the count is reached.
        cx.waker().wake_by_ref();
        future.as_mut().poll(cx).map(Some)
    })
    .await
}

/// Complete an operation although each of its futures is dropped after
/// `polls` polls.
#[macro_export]
macro_rules! dropping {
    ($polls:expr, $operation:expr) => {
        loop {
            if let Some(done) = $crate::common::poll_times($polls, $operation).await {
                break done;
            }
            ritsu::coop::yield_now().await;
        }
    };
}
