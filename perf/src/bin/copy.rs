//! Fixed in-memory endpoints and 8 KiB staging. Include recycling and
//! smol's per-call scratch allocation, exclude destination allocation.
use ritsu::{
    io::{AsyncRead, AsyncWrite, BufferPool, CopyState},
    LocalExecutor,
};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    io::{self, Read},
    pin::Pin,
    task::{Context, Poll},
    time::Instant,
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
struct Source<'a>(&'a [u8]);
impl AsyncRead for Source<'_> {
    async fn read<'a>(&'a mut self, b: &'a mut [u8]) -> io::Result<usize> {
        self.0.read(b)
    }
}
struct Sink {
    data: Vec<u8>,
    max: usize,
}
impl Sink {
    fn append(&mut self, bytes: &[u8]) -> usize {
        let n = self.max.min(bytes.len());
        self.data.extend_from_slice(&bytes[..n]);
        n
    }
}
impl AsyncWrite for Sink {
    async fn write<'a>(&'a mut self, b: &'a [u8]) -> io::Result<usize> {
        Ok(self.append(b))
    }
}
impl smol::io::AsyncWrite for Sink {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(self.append(b)))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
fn main() {
    let ex = LocalExecutor::new();
    let pool = BufferPool::new(1, 8192).unwrap();
    println!("client,bytes,max_write,round,copies,ns,p50_ns,p99_ns,allocations,requested_bytes");
    for (len, max) in [(256, 8192), (131079, 8192), (131079, 251)] {
        let data = (0..len).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        let mut sink = Sink {
            data: Vec::with_capacity(len),
            max,
        };
        for round in 0..=8 {
            for idx in 0..2 {
                let client = if (round + idx) % 2 == 0 {
                    "ritsu"
                } else {
                    "smol"
                };
                let mut samples = Vec::with_capacity(256);
                let region = Region::new(GLOBAL);
                let start = Instant::now();
                ex.run_until(async {
                    for _ in 0..256 {
                        sink.data.clear();
                        let before = Instant::now();
                        let count = if client == "ritsu" {
                            CopyState::new(pool.acquire().await)
                                .unwrap()
                                .run(&mut Source(&data), &mut sink)
                                .await
                                .unwrap()
                        } else {
                            smol::io::copy(&data[..], &mut sink).await.unwrap()
                        };
                        samples.push(before.elapsed().as_nanos());
                        assert_eq!(count, len as u64);
                        assert_eq!(sink.data, data);
                    }
                });
                let elapsed = start.elapsed().as_nanos();
                let stats = region.change();
                samples.sort_unstable();
                println!(
                    "{client},{len},{max},{round},256,{elapsed},{},{},{},{}",
                    samples[127], samples[253], stats.allocations, stats.bytes_allocated
                );
            }
        }
    }
}
