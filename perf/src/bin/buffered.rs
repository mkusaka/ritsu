//! In-memory records, identical preallocated destinations and read-ahead.
use ritsu::{
    io::{AsyncRead, BufReader},
    LocalExecutor,
};
use smol::io::AsyncBufReadExt;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    io::{self, Read},
    time::Instant,
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

struct Source<'a>(&'a [u8]);
impl AsyncRead for Source<'_> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.0.read(dst)
    }
}

fn main() {
    let ex = LocalExecutor::new();
    println!("backend,capacity,length,round,records,total_ns,p50_ns,p99_ns,allocations");
    for (length, capacity) in [(64, 256), (512, 127), (4096, 8192)] {
        let mut record = vec![b'x'; length];
        record[length - 1] = b'\n';
        let data = record.repeat(2048);
        for round in 0..=7 {
            for i in 0..2 {
                let backend = if (i + round) % 2 == 0 {
                    "ritsu"
                } else {
                    "smol"
                };
                let mut r = BufReader::with_capacity(capacity, Source(&data)).unwrap();
                let mut s = smol::io::BufReader::with_capacity(capacity, &data[..]);
                let mut dst = Vec::with_capacity(length);
                let mut times = Vec::with_capacity(2048);
                let region = Region::new(GLOBAL);
                let start = Instant::now();
                ex.run_until(async {
                    for _ in 0..2048 {
                        dst.clear();
                        let before = Instant::now();
                        let n = if backend == "ritsu" {
                            r.read_until(b'\n', &mut dst, length).await.unwrap()
                        } else {
                            s.read_until(b'\n', &mut dst).await.unwrap()
                        };
                        times.push(before.elapsed().as_nanos());
                        assert_eq!(n, length);
                        assert_eq!(dst, record);
                    }
                });
                let total = start.elapsed().as_nanos();
                let stats = region.change();
                times.sort_unstable();
                println!(
                    "{backend},{capacity},{length},{round},2048,{total},{},{},{}",
                    times[1023], times[2027], stats.allocations
                );
            }
        }
    }
}
