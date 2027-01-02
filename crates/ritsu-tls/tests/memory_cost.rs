mod common;
#[path = "../../ritsu-check/tests/memory_support/mod.rs"]
mod memory;
#[path = "../../ritsu-check/tests/memory_support/stack.rs"]
mod stack;

use common::{name, pipe, Authority, SMOOTH};
use memory::{
    heap::{Allocator, Scope},
    Level::*,
    Verdict::*,
};
use ritsu::{
    io::{TcpListener, Transfer},
    runtime::Spawner,
    sync::CancellationToken,
    Runtime,
};
use ritsu_http::{
    proto::Status,
    requests::{serve_requests, Protocol},
    Response, ServerConnection,
};
use ritsu_tls::{Acceptor, Connector};
use ritsu_ws::{frame::Role, Message, WebSocket};
use stack::{stack, Polls};
use std::{
    future::{poll_fn, Future},
    hint::black_box,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    pin::pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::*},
        Arc,
    },
    time::{Duration, Instant},
};

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

const NATIVE_STACK: bool = cfg!(all(
    not(miri),
    any(target_os = "linux", target_os = "macos"),
    any(target_arch = "aarch64", target_arch = "x86_64")
));

#[inline(never)]
fn cold(visit: bool) {
    if visit {
        cold_array();
    }
}

#[cold]
#[inline(never)]
fn cold_array() {
    let mut bytes = [0x39u8; 8192];
    black_box(&mut bytes);
}

#[inline(never)]
fn recurse(n: usize) {
    let mut bytes = [0x36u8; 1024];
    black_box(&mut bytes);
    if n > 0 {
        recurse(n - 1);
    }
    black_box(&bytes);
}

// One process with one test: the spawn census includes admission outside user polls.
#[test]
fn memory_cost() {
    stack_controls();
    spawned_task_sites();
    http1_request_sites_and_stack();
    http2_handler_stack();
    tls_and_websocket_poll_stacks();
}

fn stack_controls() {
    let probe = |name, limit, f: fn()| {
        let (_, verdict) = stack(name, Warn, limit, f);
        verdict
    };
    if NATIVE_STACK {
        assert_eq!(
            probe("cold branch not entered", 4096, || cold(black_box(false))),
            Pass
        );
        assert_eq!(probe("cold array", 4096, || cold(black_box(true))), Over);
        assert_eq!(
            probe("single small frame", 4096, || recurse(black_box(0))),
            Pass
        );
        assert_eq!(
            probe("eight recursive calls", 4096, || recurse(black_box(8))),
            Over
        );
    } else {
        assert_eq!(
            probe("unsupported stack", 4096, || cold(false)),
            Inconclusive
        );
    }
}

fn report_stack(name: &str, polls: &Polls) {
    let (bytes, thread_bytes, turns, incomplete) = polls.summary();
    println!(
        "stack,{name},{bytes},{thread_bytes},{turns},{}",
        !incomplete
    );
    assert!(turns > 0);
    if NATIVE_STACK {
        assert!(!incomplete, "{name}: probe unavailable or saturated");
        // A very short poll may fit entirely in the deliberately unpainted ABI gap.
    } else {
        assert!(incomplete);
    }
}

fn site_name(name: &str, stack: &str) -> &'static str {
    let frame = |a: &str, b: &str| {
        stack
            .lines()
            .any(|line| line.contains(a) && line.contains(b))
    };
    match name {
        "spawn" if frame("runtime::reply::", "::pair") => "reply-cell",
        "spawn" if frame("Spawner", "::submit") => "submitted-future",
        "spawn" if frame("executor::LocalExecutor", "::admit") => "runnable-signal",
        "spawn" if frame("Mutex<ritsu::runtime::reply::Pair", "::lock") => "reply-mutex",
        "spawn" if frame("executor::Signal", "::transition") => "signal-mutex",
        "http1" if frame("Incoming", "::reserve") => "request-fields",
        "http1" if stack.contains("parse::request_line") => "request-target",
        "http1" if frame("Headers", "::append_bytes") => "response-fields",
        "http1" if frame("server::Response", "::text") => "response-body",
        "http1" if stack.contains("transport::futures::guarded::") => "handler-future",
        _ => "unresolved",
    }
}

fn report_sites(name: &str, scope: &Scope) {
    let counts = scope.counts();
    let (sites, truncated) = scope.sites();
    assert!(!truncated, "{name}: incomplete site inventory");
    println!("heap,{name},{counts:?}");
    let mut observed = Vec::new();
    let stacks = std::env::var_os("RITSU_HEAP_STACKS").is_some();
    for site in sites {
        let stack = site.stack().unwrap().to_string();
        let label = site_name(name, &stack);
        println!("site,{name},{label},{},{}", site.bytes, site.realloc);
        if stacks || (cfg!(debug_assertions) && label == "unresolved") {
            println!("{stack}");
        }
        observed.push(label);
    }
    let platform = std::env::consts::OS;
    if matches!(platform, "linux" | "macos") {
        let mut expected: Vec<_> = include_str!("../../../perf/baseline/heap-sites.csv")
            .lines()
            .skip(1)
            .filter_map(|row| {
                let (op, row) = row.split_once(',')?;
                let (os, label) = row.split_once(',')?;
                (op == name && (os == "all" || os == platform)).then_some(label)
            })
            .collect();
        assert!(!expected.is_empty(), "{name}: missing heap-site inventory");
        assert_eq!(counts.calls(), expected.len(), "{name}: heap call count");
        if cfg!(debug_assertions) {
            expected.sort_unstable();
            observed.sort_unstable();
            assert_eq!(
                observed, expected,
                "{name}: changed heap sites; use RITSU_HEAP_STACKS=1 to see allocation stacks"
            );
        }
    }
}

fn spawned_task_sites() {
    memory::heap::owner("peer");
    let rt = Runtime::new(1, 16).unwrap();
    let (scope, value) = rt
        .block_on(
            rt.spawn(async {
                let spawner = Spawner::current().unwrap();
                let warm = || spawner.spawn(async { black_box(7u8) }).unwrap();
                for _ in 0..8 {
                    assert_eq!(warm().await.unwrap(), 7);
                }
                let scope = Scope::process(16);
                let value = warm().await.unwrap();
                scope.stop_process();
                (scope, value)
            })
            .unwrap(),
        )
        .unwrap();
    assert_eq!(value, 7);
    report_sites("spawn", &scope);
}

fn connect(address: SocketAddr) -> TcpStream {
    let socket = TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
}

fn http1_request_sites_and_stack() {
    const BODY: &str = "Hello from Ritsu\n";
    let rt = Runtime::new(2, 16).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let mut peer = connect(listener.local_addr().unwrap());
    let (tcp, _) = rt.block_on(listener.accept()).unwrap();
    let window = Arc::new(AtomicUsize::new(0));
    let replies = Arc::new(AtomicUsize::new(0));
    let worker = rt
        .spawn({
            let (window, replies) = (window.clone(), replies.clone());
            async move {
                let replied = AtomicBool::new(false);
                let handler = |mut x: ritsu_http::Exchange<_>| {
                    let replied = &replied;
                    async move {
                        x.respond(Response::text(Status::OK, BODY)).await?;
                        replied.store(true, Relaxed);
                        Ok(())
                    }
                };
                let connection = ServerConnection::new(tcp, Default::default());
                let mut task = pin!(connection.run(&handler));
                let scope = Scope::trace(32);
                let polls = Polls::default();
                let result = poll_fn(|cx| {
                    let outcome = match window.load(Acquire) {
                        0 => task.as_mut().poll(cx),
                        1 => scope.enter(|| task.as_mut().poll(cx)),
                        _ => polls.turn(|| task.as_mut().poll(cx)),
                    };
                    if replied.swap(false, Relaxed) {
                        replies.fetch_add(1, Release);
                    }
                    outcome
                })
                .await;
                result.unwrap();
                (scope, polls)
            }
        })
        .unwrap();
    let exchange = |peer: &mut TcpStream| {
        peer.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut buf = [0u8; 1024];
        let mut n = 0;
        while !buf[..n].ends_with(BODY.as_bytes()) {
            let got = peer.read(&mut buf[n..]).unwrap();
            assert!(got > 0);
            n += got;
        }
        assert!(buf.starts_with(b"HTTP/1.1 200"));
    };
    for stage in 0..3 {
        window.store(stage, Release);
        exchange(&mut peer);
        let deadline = Instant::now() + Duration::from_secs(5);
        while replies.load(Acquire) <= stage {
            assert!(
                Instant::now() < deadline,
                "server did not finish the reply poll"
            );
            std::thread::yield_now();
        }
    }
    drop(peer);
    let (scope, polls) = rt.block_on(worker).unwrap();
    report_sites("http1", &scope);
    report_stack("http1 connection", &polls);
}

fn http2_handler_stack() {
    let rt = Runtime::new(2, 16).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    let polls = Arc::new(Polls::default());
    let worker = rt
        .spawn(serve_requests(
            listener,
            rt.spawner(),
            Default::default(),
            stop.clone(),
            |tcp| async move { Ok((tcp, Protocol::H2)) },
            {
                let polls = polls.clone();
                move |mut request| {
                    let polls = polls.clone();
                    async move {
                        assert_eq!(request.request().path(), "/");
                        polls
                            .measure(request.respond(Response::new(Status::OK)))
                            .await
                    }
                }
            },
        ))
        .unwrap();
    let mut peer = connect(address);
    peer.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0\0\0\x06\x01\x05\0\0\0\x01\x82\x86\x84\x01\x01x").unwrap();
    for frame in 0..16 {
        let mut h = [0; 9];
        peer.read_exact(&mut h).unwrap();
        let n = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
        let mut payload = [0; 16_384];
        peer.read_exact(&mut payload[..n]).unwrap();
        assert!(!matches!(h[3], 3 | 7));
        if h[3] == 4 && h[4] == 0 {
            peer.write_all(b"\0\0\0\x04\x01\0\0\0\0").unwrap();
        }
        if h[3] == 1 && h[8] == 1 && h[4] & 1 != 0 {
            assert!(payload[..n].contains(&0x88), "200 status not received");
            break;
        }
        assert!(frame < 15, "response not received");
    }
    drop(peer);
    stop.cancel();
    rt.block_on(worker).unwrap().unwrap();
    report_stack("http2 handler reply", &polls);
}

fn tls_and_websocket_poll_stacks() {
    let rt = Runtime::new(2, 16).unwrap();
    let ca = Authority::new();
    let connector = Connector::new(Arc::new(ca.client()));
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    let (a, b) = pipe(65_536, SMOOTH, SMOOTH);
    let worker = rt
        .spawn(async move {
            let polls = Polls::default();
            polls
                .measure(async {
                    let mut stream = acceptor.accept(b).await.unwrap();
                    let mut one = [0];
                    Transfer::new(&mut one[..])
                        .read_exact(&mut stream)
                        .await
                        .unwrap();
                    Transfer::new(&one[..])
                        .write_all(&mut stream)
                        .await
                        .unwrap();
                })
                .await;
            polls
        })
        .unwrap();
    rt.block_on(async {
        let mut stream = connector.connect(name("localhost"), a).await.unwrap();
        Transfer::new(&[42][..])
            .write_all(&mut stream)
            .await
            .unwrap();
        let mut reply = [0];
        Transfer::new(&mut reply[..])
            .read_exact(&mut stream)
            .await
            .unwrap();
        assert_eq!(reply, [42]);
    });
    report_stack(
        "tls server handshake and record",
        &rt.block_on(worker).unwrap(),
    );

    let (a, b) = pipe(8192, SMOOTH, SMOOTH);
    let worker = rt
        .spawn(async move {
            let polls = Polls::default();
            let mut ws = WebSocket::new(b, Role::Server, Default::default(), Vec::new()).unwrap();
            polls
                .measure(async {
                    let Some(Message::Binary(bytes)) = ws.recv().await.unwrap() else {
                        panic!("missing binary message")
                    };
                    ws.send(bytes.as_slice()).await.unwrap();
                })
                .await;
            polls
        })
        .unwrap();
    rt.block_on(async {
        let mut ws = WebSocket::new(a, Role::Client, Default::default(), Vec::new()).unwrap();
        let data = [42u8; 125];
        ws.send(&data[..]).await.unwrap();
        let Some(Message::Binary(reply)) = ws.recv().await.unwrap() else {
            panic!("missing binary reply")
        };
        assert_eq!(reply, data);
    });
    report_stack("websocket server echo", &rt.block_on(worker).unwrap());
}
