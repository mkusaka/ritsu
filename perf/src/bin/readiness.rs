//! Same executor and loopback peer. Only the descriptor adapter changes.
#![forbid(unsafe_code)]

#[cfg(target_os = "linux")]
fn main() {
    use ritsu::LocalExecutor;
    use std::{
        io::{Read, Write},
        net::Shutdown,
        os::unix::net::UnixStream,
        time::Instant,
    };
    const N: usize = 4096;
    macro_rules! sample {
        ($label:literal,$adapter:path, $round:expr) => {{
            let (a, mut b) = UnixStream::pair().unwrap();
            let conn = <$adapter>::new(a).unwrap();
            let ex = LocalExecutor::new();
            let peer = std::thread::spawn(move || {
                let mut buf = [0; 8];
                while b.read_exact(&mut buf).is_ok() {
                    b.write_all(&buf).unwrap()
                }
            });
            let mut times = Vec::with_capacity(N);
            ex.run_until(async {
                for n in 0..(N + 128) {
                    let data = (n as u64).to_le_bytes();
                    let mut buf = [0; 8];
                    let start = Instant::now();
                    let mut off = 0;
                    while off < 8 {
                        let len = conn
                            .write_with(|mut stream| stream.write(&data[off..]))
                            .await
                            .unwrap();
                        assert_ne!(len, 0);
                        off += len;
                    }
                    let mut off = 0;
                    while off < 8 {
                        let len = conn
                            .read_with(|mut stream| stream.read(&mut buf[off..]))
                            .await
                            .unwrap();
                        assert_ne!(len, 0);
                        off += len;
                    }
                    let elapsed = start.elapsed().as_nanos();
                    assert_eq!(data, buf);
                    if n >= 128 {
                        times.push(elapsed)
                    }
                }
            });
            conn.get_ref().shutdown(Shutdown::Both).unwrap();
            peer.join().unwrap();
            times.sort_unstable();
            println!(
                "{},{},{},{},{},{}",
                $label,
                $round,
                N,
                times[N / 2],
                times[N * 99 / 100],
                times[N * 999 / 1000]
            );
        }};
    }
    println!("adapter,round,trips,p50_ns,p99_ns,p999_ns");
    for round in 0..8 {
        if round % 2 == 0 {
            sample!("ritsu", ritsu::io::Async<UnixStream>, round);
            sample!("async-io", async_io::Async<UnixStream>, round);
        } else {
            sample!("async-io", async_io::Async<UnixStream>, round);
            sample!("ritsu", ritsu::io::Async<UnixStream>, round);
        }
    }
}
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Linux epoll benchmark")
}
