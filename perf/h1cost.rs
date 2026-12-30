// Built as an example in each archived ritsu-tls crate by h1cost.py.
#[path = "../tests/common/mod.rs"]
mod common;
use common::{name, pipe, run, Authority, SMOOTH};
use ritsu::{future::try_join, io::Transfer};
use ritsu_http::{
    proto::{BodyDecoder, BodyEvent, Headers, Limits, Method, RequestParser},
    ClientConnection,
};
use ritsu_tls::{Acceptor, Connector};
use ritsu_ws::{
    frame::{Decoder, Encoder, Event, Opcode, Role},
    Message,
};
use std::{hint::black_box, sync::Arc};

#[cfg(counts)]
mod meter {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        sync::atomic::{AtomicUsize, Ordering::Relaxed},
    };
    static ALLOC: AtomicUsize = AtomicUsize::new(0);
    static REALLOC: AtomicUsize = AtomicUsize::new(0);
    struct Counter;
    #[global_allocator]
    static GLOBAL: Counter = Counter;
    // SAFETY: forward the original layout and pointer unchanged to System.
    unsafe impl GlobalAlloc for Counter {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            ALLOC.fetch_add(1, Relaxed);
            unsafe { System.alloc(l) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            REALLOC.fetch_add(1, Relaxed);
            unsafe { System.realloc(p, l, n) }
        }
    }
    pub fn start() -> usize {
        ALLOC.store(0, Relaxed);
        REALLOC.store(0, Relaxed);
        0
    }
    pub fn finish(_: usize, n: usize, copies: usize) {
        let a = ALLOC.load(Relaxed);
        let r = REALLOC.load(Relaxed);
        println!("{n} {a} {r} {copies}");
    }
}
#[cfg(not(counts))]
mod meter {
    pub fn start() -> usize {
        // Linux x86-64 and arm64 CLOCK_PROCESS_CPUTIME_ID, including system time.
        unsafe extern "C" {
            fn clock_gettime(id: i32, ts: *mut [i64; 2]) -> i32;
        }
        let mut ts = [0; 2];
        // SAFETY: timespec is two longs on this target.
        assert_eq!(unsafe { clock_gettime(2, &mut ts) }, 0);
        (ts[0] * 1_000_000_000 + ts[1]) as usize
    }
    pub fn finish(begin: usize, n: usize, _: usize) {
        println!("{}", (start() - begin) as f64 / n as f64);
    }
}

fn http(case: &str, n: usize) {
    let get =
        "GET / HTTP/1.1\r\nHost: a\r\nA: 1\r\nB: 2\r\nC: 3\r\nD: 4\r\nE: 5\r\nF: 6\r\nG: 7\r\n\r\n";
    let (wire, batch, payload) = match case {
        "get" => (get.to_owned(), 1, 0),
        "pipeline" => (get.repeat(8), 8, 0),
        "chunked" => (
            format!(
                "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n{}0\r\n\r\n",
                format!("400\r\n{}\r\n", "x".repeat(1024)).repeat(4)
            ),
            1,
            4096,
        ),
        "body" => (
            format!(
                "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1048576\r\n\r\n{}",
                "x".repeat(1 << 20)
            ),
            1,
            1 << 20,
        ),
        _ => panic!("unknown case"),
    };
    let limits = Limits::default();
    let mut parser = RequestParser::new(limits);
    let mut dst = [0; 16384];
    let mut copies = 0;
    let begin = meter::start();
    for _ in 0..n {
        let mut rest = black_box(wire.as_bytes());
        for _ in 0..batch {
            let (used, head) = parser.parse(rest).unwrap();
            let head = black_box(head.unwrap());
            rest = &rest[used..];
            let mut body = BodyDecoder::new(head.framing, limits);
            let mut total = 0;
            loop {
                let (used, event) = body.decode(rest, dst.len()).unwrap();
                rest = &rest[used..];
                match event {
                    BodyEvent::Data(data) => {
                        dst[..data.len()].copy_from_slice(data);
                        black_box(&dst[..data.len()]);
                        total += data.len();
                    }
                    BodyEvent::End => break,
                    BodyEvent::NeedInput => panic!("incomplete input"),
                }
            }
            assert_eq!(total, payload);
            copies += total;
        }
        assert!(rest.is_empty());
    }
    meter::finish(begin, batch * n, copies);
}

fn ws(size: usize, n: usize) {
    let mut wire = Vec::new();
    let payload = vec![42; size];
    Encoder::new(Role::Client)
        .encode(
            true,
            Opcode::Binary,
            &payload,
            Some([1, 2, 3, 4]),
            &mut wire,
        )
        .unwrap();
    let mut decoder = Decoder::new(Role::Server, Default::default());
    let mut copies = 0;
    let begin = meter::start();
    for _ in 0..n {
        let (used, event) = decoder.decode(black_box(&mut wire)).unwrap();
        assert_eq!(used, wire.len());
        let Some(Event::Message(Message::Binary(data))) = event else {
            panic!("missing message")
        };
        assert_eq!(black_box(&data).len(), size);
        #[cfg(counts)]
        assert_eq!(data, payload);
        copies += data.len();
    }
    meter::finish(begin, n, copies);
}

async fn tls(size: usize, n: usize) {
    let ca = Authority::new();
    let connector = Connector::new(Arc::new(ca.client()));
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    let (a, b) = pipe(65536, SMOOTH, SMOOTH);
    #[cfg(counts)]
    let tap = a.outgoing();
    let (mut tx, mut rx) = try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
        .await
        .unwrap();
    let src = vec![42; size];
    let mut dst = vec![0; size];
    let mut begin = 0;
    let mut copies = 0;
    for i in 0..=n {
        if i == 1 {
            begin = meter::start();
        }
        Transfer::new(&src[..]).write_all(&mut tx).await.unwrap();
        tx.flush().await.unwrap();
        #[cfg(counts)]
        if i > 0 {
            copies += 2 * tap.buffered();
        }
        Transfer::new(&mut dst[..])
            .read_exact(&mut rx)
            .await
            .unwrap();
        black_box(&dst);
        copies += if i == 0 { 0 } else { dst.len() };
    }
    meter::finish(begin, n, copies);
    assert_eq!(src, dst);
}

async fn roundtrip(case: &str, n: usize) {
    let (request, reply) = match case {
        "small" => (125, 125),
        "16k" | "fragmented" => (125, 16384),
        "download" => (125, 1 << 20),
        "upload" => (1 << 20, 125),
        _ => panic!("unknown TLS case"),
    };
    let ca = Authority::new();
    let connector = Connector::new(Arc::new(ca.client()));
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    // Each entire flight must fit before the other end starts reading.
    let script = if case == "fragmented" {
        common::Script {
            chunk: 193,
            ..SMOOTH
        }
    } else {
        SMOOTH
    };
    let (a, b) = pipe(2 << 20, script, script);
    #[cfg(counts)]
    let taps = [a.outgoing(), b.outgoing()];
    let (mut client, mut server) =
        try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
            .await
            .unwrap();
    let request = vec![42; request];
    let reply = vec![17; reply];
    let mut received = vec![0; request.len()];
    let mut response = vec![0; reply.len()];
    #[cfg(not(counts))]
    let mut latency = Vec::with_capacity(n);
    #[cfg(pipe_counts)]
    let mut warm_reads = 0;
    let mut copies = 0;
    let mut begin = 0;
    for i in 0..=n {
        if i == 1 {
            #[cfg(pipe_counts)]
            {
                warm_reads = taps[0].reads() + taps[1].reads();
            }
            begin = meter::start();
        }
        #[cfg(not(counts))]
        let start = std::time::Instant::now();
        client.write_all(&request).await.unwrap();
        client.flush().await.unwrap();
        #[cfg(counts)]
        if i > 0 {
            copies += 2 * taps[0].buffered();
        }
        server.read_exact(&mut received).await.unwrap();
        black_box(&received);
        server.write_all(&reply).await.unwrap();
        server.flush().await.unwrap();
        #[cfg(counts)]
        if i > 0 {
            copies += 2 * taps[1].buffered();
        }
        client.read_exact(&mut response).await.unwrap();
        black_box(&response);
        if i > 0 {
            #[cfg(not(counts))]
            latency.push(start.elapsed().as_nanos());
            copies += request.len() + reply.len();
        }
    }
    meter::finish(begin, n, copies);
    #[cfg(pipe_counts)]
    println!(
        "pipe reads: {}",
        taps[0].reads() + taps[1].reads() - warm_reads
    );
    #[cfg(not(counts))]
    println!(
        "{}",
        latency.select_nth_unstable((99 * n).div_ceil(100) - 1).1
    );
    assert_eq!(received, request);
    assert_eq!(response, reply);
}

async fn client(n: usize) {
    use ritsu::{future::join, io::AsyncRead};
    let (a, mut peer) = pipe(4096, SMOOTH, SMOOTH);
    let mut conn = ClientConnection::new(a, Default::default());
    let mut headers = Headers::new();
    headers.append("Host", "a").unwrap();
    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
    let mut request = [0; 4096];
    let mut copies = 0;
    let begin = meter::start();
    for _ in 0..n {
        let (head, bytes) = join(conn.send(&Method::Get, "/", &headers, b""), async {
            let len = peer.read(&mut request).await.unwrap();
            assert!(request[..len].ends_with(b"\r\n\r\n"));
            Transfer::new(&response[..])
                .write_all(&mut peer)
                .await
                .unwrap();
            len
        })
        .await;
        black_box(head.unwrap());
        assert_eq!(conn.read(&mut [0; 1]).await.unwrap(), 0);
        assert!(conn.is_reusable());
        copies += 2 * (bytes + response.len());
    }
    meter::finish(begin, n, copies);
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let n = args[2].parse().unwrap();
    match args[1].split_once('-') {
        Some(("ws", size)) => ws(size.parse().unwrap(), n),
        Some(("tls", size)) => run(tls(size.parse().unwrap(), n)),
        Some(("roundtrip", case)) => run(roundtrip(case, n)),
        _ if args[1] == "client" => run(client(n)),
        _ => http(&args[1], n),
    }
}
