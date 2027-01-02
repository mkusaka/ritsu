//! One test in this process: count live requested bytes, including runtime overhead.
#![deny(clippy::undocumented_unsafe_blocks)]
use facade::{
    proto::Status,
    requests::{serve_requests, Protocol},
    Response, ServeConfig,
};
use ritsu::{io::TcpListener, sync::CancellationToken, Runtime};
#[cfg(feature = "unstable-h2")]
use ritsu_http as facade;
#[cfg(not(feature = "unstable-h2"))]
use ritsu_http_replay as facade;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    io::{Read, Write},
    net::TcpStream,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Duration,
};

struct Counting;
#[global_allocator]
static ALLOC: Counting = Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forward the original pointer and layout unchanged, without allocating in the counter.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies a valid nonzero GlobalAlloc layout.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size(), Relaxed);
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: this forwards the caller's live System allocation and original layout.
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }
}

fn exchange(socket: &mut TcpStream, protocol: Protocol) {
    let mut buf = [0; 16384];
    if protocol == Protocol::Http11 {
        socket
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut n = 0;
        while !buf[..n].ends_with(b"\r\n\r\n") {
            let read = socket.read(&mut buf[n..]).unwrap();
            assert_ne!(read, 0);
            n += read;
        }
        assert!(buf.starts_with(b"HTTP/1.1 200"));
    } else {
        socket
            .write_all(
                b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\
            \0\0\0\x04\0\0\0\0\0\
            \0\0\x06\x01\x05\0\0\0\x01\x82\x86\x84\x01\x01x",
            )
            .unwrap();
        loop {
            let mut h = [0; 9];
            socket.read_exact(&mut h).unwrap();
            let n = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
            socket.read_exact(&mut buf[..n]).unwrap();
            assert!(!matches!(h[3], 3 | 7));
            if h[3] == 4 && h[4] == 0 {
                socket.write_all(b"\0\0\0\x04\x01\0\0\0\0").unwrap();
            }
            if matches!(h[3], 0 | 1) && h[4] & 1 != 0 {
                break;
            }
        }
    }
}

#[test]
fn live_bytes_per_keep_alive_connection_fit_the_admission_charge() {
    let rt = Runtime::new(1, 64).unwrap();
    for (protocol, charge) in [(Protocol::Http11, 226544), (Protocol::H2, 458752)] {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let mut servers = rt.join_set();
        let config = ServeConfig::default();
        assert_eq!(config.protocol_budget, 512 << 20);
        let monitor = config.monitor.clone();
        servers
            .spawn(serve_requests(
                listener,
                rt.spawner(),
                config,
                stop.clone(),
                move |tcp| async move { Ok((tcp, protocol)) },
                |mut x| async move { x.respond(Response::new(Status::OK)).await },
            ))
            .ok()
            .unwrap();
        let mut clients = Vec::with_capacity(16);
        let before = LIVE.load(Relaxed);
        for _ in 0..16 {
            let mut socket = TcpStream::connect(addr).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            exchange(&mut socket, protocol);
            clients.push(socket);
        }
        assert_eq!(monitor.stats().connections, clients.len());
        assert_eq!(monitor.stats().total_requests, clients.len() as u64);
        let bytes = (LIVE.load(Relaxed) - before).div_ceil(clients.len());
        eprintln!("{protocol:?}: {bytes} live bytes/connection, charge {charge}");
        assert!(bytes > 0 && bytes < charge);
        drop(clients);
        stop.cancel();
        rt.block_on(servers.join_next())
            .unwrap()
            .1
            .unwrap()
            .unwrap();
    }
}
