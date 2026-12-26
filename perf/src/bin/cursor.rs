//! Matched cached file seek, read, seek, write and flush.
use ritsu::{
    fs::{AsyncSeek, FileSystem},
    io::{AsyncRead, AsyncWrite},
    LocalExecutor,
};
use smol::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    io::{self, SeekFrom, Write},
    time::Instant,
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("ritsu-cursor-{}", std::process::id()));
    let mut f = std::fs::File::create_new(&path)?;
    f.write_all(&[17; 8192])?;
    drop(f);
    let fs = FileSystem::new(1, 2)?;
    let ex = LocalExecutor::new();
    let result = ex.run_until(async {
        let mut r = fs
            .open_with(&path, {
                let mut opts = std::fs::OpenOptions::new();
                opts.read(true).write(true);
                opts
            })
            .await?;
        let mut s = smol::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .await?;
        println!("backend,round,cycles,total_ns,p50_ns,p99_ns,allocations,bytes");
        for round in 0..=7 {
            for i in 0..3 {
                let backend = ["ritsu", "ritsu-owned", "smol"][(round + i) % 3];
                let mut owned = vec![0u8; 4096];
                let mut times = Vec::with_capacity(256);
                let region = Region::new(GLOBAL);
                let start = Instant::now();
                let mut buf = [0u8; 4096];
                for n in 0..256 {
                    let before = Instant::now();
                    let offset = (n % 2) * 4096;
                    if backend == "ritsu-owned" {
                        owned.fill(0);
                    } else {
                        buf.fill(0);
                    }
                    macro_rules! cycle {
                        ($file:ident) => {{
                            assert_eq!($file.seek(SeekFrom::Start(offset)).await?, offset);
                            assert_eq!($file.read(&mut buf).await?, buf.len());
                            assert_eq!(buf, [17; 4096]);
                            assert_eq!($file.seek(SeekFrom::Start(offset)).await?, offset);
                            assert_eq!($file.write(&buf).await?, buf.len());
                            $file.flush().await?;
                        }};
                    }
                    if backend == "ritsu" {
                        cycle!(r)
                    } else if backend == "ritsu-owned" {
                        assert_eq!(r.seek(SeekFrom::Start(offset)).await?, offset);
                        let (read, n) = r.read_owned(owned).await?;
                        assert_eq!(n?, 4096);
                        assert_eq!(read, [17; 4096]);
                        assert_eq!(r.seek(SeekFrom::Start(offset)).await?, offset);
                        let (write, n) = r.write_owned(read).await?;
                        assert_eq!(n?, 4096);
                        owned = write;
                        r.flush().await?;
                    } else {
                        cycle!(s)
                    }
                    times.push(before.elapsed().as_nanos());
                }
                let total = start.elapsed().as_nanos();
                let stats = region.change();
                times.sort_unstable();
                println!(
                    "{backend},{round},256,{total},{},{},{},{}",
                    times[127], times[253], stats.allocations, stats.bytes_allocated
                );
            }
        }
        Ok(())
    });
    fs.shutdown();
    std::fs::remove_file(path)?;
    result
}
