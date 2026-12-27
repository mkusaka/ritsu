//! Compare public clients on one executor with the same blocking echo peers.
#![forbid(unsafe_code)]
use smol::io::{AsyncReadExt, AsyncWriteExt};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, UdpSocket},
    thread,
    time::{Duration, Instant},
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 4096;
const WARM: usize = 128;
const LIMIT: Duration = Duration::from_secs(10);

fn main() {
    let local = SocketAddr::from(([127, 0, 0, 1], 0));
    let executor = ritsu::LocalExecutor::new();
    macro_rules! sample {
        ($round:expr,$label:literal,$protocol:literal,$payload:ident,$reply:ident,$setup:expr,$socket:ident,$exchange:block) => {{
            let (remote,peer)=$setup;
            executor.run_until(ritsu::time::timeout(LIMIT,async {
                let mut client=remote.await; let $socket=&mut client;
                let mut samples=Vec::with_capacity(N);
                let mut stats=Region::new(GLOBAL);
                for i in 0..N+WARM{
                    if i==WARM {stats.reset();}
                    let $payload=(i as u64).to_le_bytes();
                    let mut $reply=[0u8;8];
                    let start=Instant::now();
                    $exchange
                    let ns=start.elapsed().as_nanos();
                    assert_eq!($payload,$reply);
                    if i>=WARM {samples.push(ns);}
                }
                let delta=stats.change();
                samples.sort_unstable();
                println!("{},{},{},{},{},{},{},{},{}", $protocol,$label,$round,N,samples[N/2],samples[N*99/100],samples[N*999/1000],delta.allocations,delta.bytes_allocated);
            })).expect("loopback timed out");
            peer.join().unwrap();
        }};
    }
    macro_rules! run {
        ($round:expr,$label:literal,$stream:path,$udp:expr) => {{
            sample!(
                $round,
                $label,
                "tcp",
                data,
                buf,
                {
                    let server = TcpListener::bind(local).unwrap();
                    let addr = server.local_addr().unwrap();
                    (
                        async move { <$stream>::connect(addr).await.unwrap() },
                        thread::spawn(move || {
                            let mut stream = server.accept().unwrap().0;
                            stream.set_read_timeout(Some(LIMIT)).unwrap();
                            stream.set_write_timeout(Some(LIMIT)).unwrap();
                            let mut packet = [0; 8];
                            for _ in 0..N + WARM {
                                stream.read_exact(&mut packet).unwrap();
                                stream.write_all(&packet).unwrap();
                            }
                        }),
                    )
                },
                socket,
                {
                    let conn = &mut *socket;
                    conn.write_all(&data).await.unwrap();
                    conn.read_exact(&mut buf).await.unwrap();
                }
            );
            sample!(
                $round,
                $label,
                "udp",
                data,
                buf,
                {
                    let server = UdpSocket::bind(local).unwrap();
                    server.set_read_timeout(Some(LIMIT)).unwrap();
                    let addr = server.local_addr().unwrap();
                    (
                        $udp(addr),
                        thread::spawn(move || {
                            let mut packet = [0; 9];
                            for _ in 0..N + WARM {
                                let (n, from) = server.recv_from(&mut packet).unwrap();
                                assert_eq!(n, 8);
                                assert_eq!(server.send_to(&packet[..n], from).unwrap(), n);
                            }
                        }),
                    )
                },
                socket,
                {
                    assert_eq!(socket.send(&data).await.unwrap(), 8);
                    assert_eq!(socket.recv(&mut buf).await.unwrap(), 8);
                }
            );
        }};
    }
    let native = |addr: SocketAddr| async move {
        let socket = ritsu::io::UdpSocket::bind(local).unwrap();
        socket.connect(addr).unwrap();
        socket
    };
    let other = |addr: SocketAddr| async move {
        let socket = smol::net::UdpSocket::bind(local).await.unwrap();
        socket.connect(addr).await.unwrap();
        socket
    };
    println!("protocol,client,round,trips,p50_ns,p99_ns,p999_ns,allocations,bytes");
    for round in 0..8 {
        if round % 2 == 0 {
            run!(round, "ritsu", ritsu::io::TcpStream, native);
            run!(round, "smol", smol::net::TcpStream, other);
        } else {
            run!(round, "smol", smol::net::TcpStream, other);
            run!(round, "ritsu", ritsu::io::TcpStream, native);
        }
    }
}
