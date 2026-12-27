//! Ways to hand the bytes of a Ritsu stream to hyper. The first one that proves
//! itself moves to ritsu-compat. All of them are safe code.
use hyper::rt::{Read, ReadBufCursor, Write};
use ritsu::io::{PollRead, PollState, PollWrite};
use ritsu_compat::Compat;
use std::{
    cell::RefCell,
    io::{self, IoSlice},
    pin::Pin,
    task::{ready, Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const FIRST: usize = 8 * 1024;

/// The room to offer to the next read. It doubles when a read fills it and
/// halves when one leaves three quarters of it empty.
struct Room {
    now: usize,
    most: usize,
}
impl Room {
    fn new(most: usize) -> Self {
        Self { now: FIRST, most }
    }
    fn record(&mut self, offered: usize, count: usize) {
        if count == offered && offered == self.now {
            self.now = self.most.min(2 * self.now);
        } else if count < self.now / 4 {
            self.now = FIRST.max(self.now / 2);
        }
    }
}

/// Where the bytes go before they are copied to hyper.
enum Memory {
    /// A buffer of the connection, given back while it waits.
    Own(Vec<u8>),
    /// A buffer of the thread, cleared after each read.
    Thread,
}

/// Reads into other memory, then copies.
pub struct Copying<T> {
    stream: Compat<T>,
    state: PollState,
    room: Room,
    memory: Memory,
}
impl<T> Copying<T> {
    pub fn own(stream: T, most: usize) -> Self {
        Self::new(stream, most, Memory::Own(Vec::new()))
    }
    pub fn thread(stream: T, most: usize) -> Self {
        Self::new(stream, most, Memory::Thread)
    }
    fn new(stream: T, most: usize, memory: Memory) -> Self {
        Self {
            stream: Compat::new(stream),
            state: PollState::new(),
            room: Room::new(most),
            memory,
        }
    }
}

thread_local! {
    static SHARED: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

impl<T: PollRead + Unpin> Read for Copying<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut dst: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let offered = dst.remaining().min(this.room.now);
        let stream = this.stream.get_mut();
        let result = match &mut this.memory {
            Memory::Own(memory) => {
                if memory.len() < offered {
                    *memory = vec![0; offered];
                }
                let free = &mut memory[..offered];
                let result = stream.poll_read(&mut this.state, cx, free);
                match result {
                    Poll::Ready(Ok(count)) => dst.put_slice(&free[..count]),
                    _ => *memory = Vec::new(),
                }
                result
            }
            Memory::Thread => SHARED.with_borrow_mut(|memory| {
                if memory.len() < offered {
                    memory.resize(offered, 0);
                }
                let free = &mut memory[..offered];
                let result = stream.poll_read(&mut this.state, cx, free);
                if let Poll::Ready(Ok(count)) = result {
                    dst.put_slice(&free[..count]);
                }
                free.fill(0);
                result
            }),
        };
        let count = ready!(result)?;
        this.room.record(offered, count);
        Poll::Ready(Ok(()))
    }
}

/// Reads into the memory of hyper. The one unsafe step is in `TokioIo` of
/// hyper-util, so use this as `TokioIo<Direct<T>>`.
pub struct Direct<T> {
    stream: Compat<T>,
    state: PollState,
    room: Room,
}
impl<T> Direct<T> {
    pub fn new(stream: T, most: usize) -> Self {
        Self {
            stream: Compat::new(stream),
            state: PollState::new(),
            room: Room::new(most),
        }
    }
}
impl<T: PollRead + Unpin> AsyncRead for Direct<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let offered = dst.remaining().min(this.room.now);
        let free = dst.initialize_unfilled_to(offered);
        let count = ready!(this.stream.get_mut().poll_read(&mut this.state, cx, free))?;
        dst.advance(count);
        this.room.record(offered, count);
        Poll::Ready(Ok(()))
    }
}

impl<T: PollWrite + Unpin> Write for Copying<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        Write::poll_write(Pin::new(&mut self.stream), cx, src)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Write::poll_write_vectored(Pin::new(&mut self.stream), cx, src)
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Write::poll_flush(Pin::new(&mut self.stream), cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Write::poll_shutdown(Pin::new(&mut self.stream), cx)
    }
}

impl<T: PollWrite + Unpin> AsyncWrite for Direct<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.stream), cx, src)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        AsyncWrite::poll_write_vectored(Pin::new(&mut self.stream), cx, src)
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.stream), cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.stream), cx)
    }
}
