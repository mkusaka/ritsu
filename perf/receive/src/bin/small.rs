//! Nanoseconds that `Compat` adds to one read, from a source in memory. The best
//! of many rounds, so that other work on the machine matters little.
use hyper::rt::{Read, ReadBuf};
use ritsu::io::{PollRead, PollState};
use ritsu_compat::Compat;
use std::{
    hint::black_box,
    io,
    mem::MaybeUninit,
    pin::Pin,
    task::{Context, Poll, Waker},
    time::Instant,
};

/// Returns this many bytes, already written, or as many as fit.
struct Source(usize);
impl PollRead for Source {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if self.0 == 0 {
            return Poll::Pending;
        }
        let count = self.0.min(dst.len());
        dst[..count].fill(1);
        Poll::Ready(Ok(count))
    }
}

fn main() {
    let mut memory = vec![MaybeUninit::uninit(); 512 * 1024];
    let mut stream = Compat::new(Source(0));
    let mut read = |count: usize| {
        stream.get_mut().0 = count;
        let mut dst = ReadBuf::uninit(&mut memory);
        let mut cx = Context::from_waker(Waker::noop());
        let _ = black_box(Pin::new(&mut stream).poll_read(&mut cx, dst.unfilled()));
    };
    let best = |work: &mut dyn FnMut() -> f64| (0..300).map(|_| work()).fold(f64::MAX, f64::min);
    for (name, count) in [
        ("pending", 0),
        ("64 bytes", 64),
        ("1 KiB", 1024),
        ("8 KiB", 8192),
    ] {
        let nanos = best(&mut || {
            // Leave an earlier burst behind.
            (0..4).for_each(|_| read(64));
            let start = Instant::now();
            (0..1000).for_each(|_| read(count));
            start.elapsed().as_nanos() as f64 / 1000.0
        });
        println!("{name}, each,{nanos:.0}");
    }
    for (name, count) in [("pending", 0), ("64 bytes", 64)] {
        let nanos = best(&mut || {
            (0..8).for_each(|_| read(1 << 20));
            let start = Instant::now();
            read(count);
            start.elapsed().as_nanos() as f64
        });
        println!("{name}, first one after a burst,{nanos:.0}");
    }
}
