//! One protocol and runtime per process. No elapsed-time measurements.
mod count;
use count::owner;
#[path = "../../../crates/ritsu-check/tests/memory_support/mod.rs"]
mod memory;
use futures_util::StreamExt;
use hyper_util::rt::{TokioExecutor, TokioIo};
use ritsu::io::{AsyncRead, AsyncWrite, PollRead, PollWrite};
use ritsu_http::{proto::Status, Response, ServerConnection};
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc, Mutex,
    },
    task::{Poll, Waker},
};
use tokio::io::AsyncReadExt;
use tokio_rustls::rustls::{self, pki_types::PrivatePkcs8KeyDer};
use tokio_tungstenite::{tungstenite::protocol::Role, WebSocketStream};

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;
const N: usize = 16 * (16384 + 1);
#[derive(Default)]
struct Signal {
    parked: Mutex<Option<Waker>>,
    received: AtomicUsize,
    established: AtomicBool,
}
impl Signal {
    fn sync(&self) {
        // Force one more poll after the peer observed the response.
        let take = || loop {
            if let Some(w) = self.parked.lock().unwrap().take() {
                break w;
            }
            std::thread::yield_now();
        };
        take().wake();
        drop(take());
    }
}
async fn watch(job: impl Future<Output = ()>, signal: Arc<Signal>, kind: &str) {
    let mut job = std::pin::pin!(job);
    poll_fn(move |cx| {
        owner(if kind == "https" && !signal.established.load(SeqCst) {
            "tls-setup"
        } else {
            "protocol"
        });
        assert!(job.as_mut().poll(cx).is_pending(), "unexpected close");
        owner("task");
        *signal.parked.lock().unwrap() = Some(cx.waker().clone());
        Poll::Pending
    })
    .await
}
fn boxed(f: impl Future<Output = ()> + Send + 'static) -> Job {
    owner("frame");
    let job = Box::pin(f);
    owner("task");
    job
}
fn native<S: AsyncRead + AsyncWrite + PollRead + PollWrite + 'static, T: ritsu_tls::Transport>(
    s: S,
    kind: &str,
    config: Arc<rustls::ServerConfig>,
    signal: Arc<Signal>,
    split: fn(S) -> T,
) -> Job {
    match kind {
        "timer" => boxed(async move {
            let _keep = s;
            ritsu::time::sleep(std::time::Duration::from_secs(60)).await;
        }),
        "tcp" => boxed(async move {
            let mut s = s;
            panic!("idle read completed: {:?}", s.read(&mut [0]).await);
        }),
        "h1" => boxed(async move {
            ServerConnection::new(s, Default::default())
                .run(&|mut x| async move { x.respond(Response::new(Status::OK)).await })
                .await
                .unwrap();
        }),
        "https" => boxed(async move {
            let io = ritsu_tls::Acceptor::new(config)
                .accept(split(s))
                .await
                .unwrap();
            owner("protocol");
            signal.established.store(true, SeqCst);
            ServerConnection::new(io, Default::default())
                .run(&|mut x| async move {
                    let mut body = [0; 1024];
                    loop {
                        let n = x.read(&mut body).await?;
                        if n == 0 {
                            break;
                        }
                        assert!(body[..n].iter().all(|&b| b == 42));
                    }
                    x.respond(Response::new(Status::OK)).await
                })
                .await
                .unwrap();
        }),
        "h2" => boxed(ritsu_http::scripted_peer::idle_driver(s)),
        "ws" => boxed(async move {
            ritsu_ws::WebSocket::new(s, ritsu_ws::frame::Role::Server, Default::default(), vec![])
                .unwrap()
                .recv()
                .await
                .unwrap();
        }),
        "tls" => boxed(async move {
            let mut io = ritsu_tls::Acceptor::new(config)
                .accept(ritsu_tls::Unsplit(s))
                .await
                .unwrap();
            loop {
                let mut b = [0; 1024];
                let n = io.read(&mut b).await.unwrap();
                check(&signal, &b[..n]);
            }
        }),
        _ => unreachable!(),
    }
}
fn check(signal: &Signal, b: &[u8]) {
    assert!(!b.is_empty() && b.iter().all(|&x| x == 42));
    signal.received.fetch_add(b.len(), SeqCst);
}
fn reference(
    mut s: tokio::net::TcpStream,
    kind: &str,
    config: Arc<rustls::ServerConfig>,
    signal: Arc<Signal>,
) -> Job {
    let service = hyper::service::service_fn(|_| async {
        Ok::<_, std::convert::Infallible>(hyper::Response::new(
            http_body_util::Empty::<bytes::Bytes>::new(),
        ))
    });
    match kind {
        "timer" => boxed(async move {
            let _keep = s;
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }),
        "tcp" => boxed(async move {
            panic!("idle read completed: {:?}", s.read(&mut [0]).await);
        }),
        "h1" => boxed(async move {
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(s), service)
                .await
                .unwrap();
        }),
        "https" => boxed(async move {
            use http_body_util::BodyExt;
            let io = tokio_rustls::TlsAcceptor::from(config)
                .accept(s)
                .await
                .unwrap();
            owner("protocol");
            signal.established.store(true, SeqCst);
            let service = hyper::service::service_fn(
                |req: hyper::Request<hyper::body::Incoming>| async move {
                    let mut body = req.into_body();
                    while let Some(frame) = body.frame().await {
                        assert!(frame?.into_data().unwrap().iter().all(|&b| b == 42));
                    }
                    Ok::<_, hyper::Error>(hyper::Response::new(
                        http_body_util::Empty::<bytes::Bytes>::new(),
                    ))
                },
            );
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(io), service)
                .await
                .unwrap();
        }),
        "h2" => boxed(async move {
            hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(s), service)
                .await
                .unwrap();
        }),
        "ws" => boxed(async move {
            WebSocketStream::from_raw_socket(s, Role::Server, None)
                .await
                .next()
                .await
                .unwrap()
                .unwrap();
        }),
        "tls" => boxed(async move {
            let mut io = tokio_rustls::TlsAcceptor::from(config)
                .accept(s)
                .await
                .unwrap();
            loop {
                let mut b = [0; 1024];
                let n = io.read(&mut b).await.unwrap();
                check(&signal, &b[..n]);
            }
        }),
        _ => unreachable!(),
    }
}
fn request(io: &mut (impl Read + Write), len: usize) {
    let head = format!("POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: {len}\r\n\r\n");
    io.write_all(head.as_bytes()).unwrap();
    io.write_all(&[42; 16384][..len]).unwrap();
    io.flush().unwrap();
    let mut reply = vec![];
    while !reply.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        io.read_exact(&mut b).unwrap();
        reply.push(b[0]);
    }
    assert!(reply.starts_with(b"HTTP/1.1 200"));
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let core = args[1].as_str();
    let kind = ["tcp", "timer", "h1", "h2", "ws", "tls", "https"]
        .into_iter()
        .find(|k| *k == args[2])
        .expect("unknown protocol");
    // A variable-length ECDSA signature changes the retained flight by a byte or two.
    let keys = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
        .unwrap()
        .self_signed(&keys)
        .unwrap();
    let key = PrivatePkcs8KeyDer::from(keys.serialize_der());
    let mut config = ritsu_tls::server_config(vec![cert.der().clone()], key.into()).unwrap();
    if kind == "https" {
        // Match the replacement hold: no tickets or shared session cache.
        config.send_tls13_tickets = 0;
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    }
    let config = Arc::new(config);
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let mut client = ritsu_tls::client_config(roots).unwrap();
    client.resumption = rustls::client::Resumption::disabled();
    let client = Arc::new(client);
    let rt = ritsu_http::scripted_peer::runtime();
    let proto = ritsu_core_proto::runtime::Builder::new(1).build().unwrap();
    let tokio = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let _enter = tokio.enter();
    let listen = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut peers = vec![];
    for i in 0..32 {
        let mut peer = TcpStream::connect(listen.local_addr().unwrap()).unwrap();
        let s = listen.accept().unwrap().0;
        s.set_nonblocking(true).unwrap();
        if kind == "https" {
            peer.set_nodelay(true).unwrap();
            s.set_nodelay(true).unwrap();
        }
        let signal = Arc::<Signal>::default();
        let notify = signal.clone();
        let cfg = config.clone();
        owner("task");
        let census = memory::heap::Scope::process(0);
        macro_rules! connection {
            ($socket:ty, $make:ident $(, $split:expr)?) => {{
                let setup = async move {
                    owner("registration");
                    let socket = <$socket>::from_std(s).unwrap();
                    let f = $make(socket, kind, cfg, notify $(, $split)?);
                    owner(if kind == "https" {
                        "tls-setup"
                    } else {
                        "protocol"
                    });
                    f.await
                };
                watch(setup, signal.clone(), kind)
            }};
        }
        match core {
            "current" => rt
                .spawn(connection!(
                    ritsu::io::TcpStream,
                    native,
                    ritsu::io::TcpStream::into_split
                ))
                .unwrap()
                .detach(),
            "proto" => proto
                .spawn(connection!(
                    ritsu_core_proto::net::TcpStream,
                    native,
                    ritsu_core_proto::net::TcpStream::into_split
                ))
                .detach(),
            "tokio" => drop(tokio.spawn(connection!(tokio::net::TcpStream, reference))),
            _ => unreachable!(),
        }
        owner("peer");
        let mut tls = None;
        match kind {
            "h1" => {
                peer.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
                    .unwrap();
                let mut reply = vec![];
                while !reply.ends_with(b"\r\n\r\n") {
                    let mut b = [0];
                    peer.read_exact(&mut b).unwrap();
                    reply.push(b[0]);
                }
                assert!(reply.starts_with(b"HTTP/1.1 200"));
            }
            "h2" => {
                peer.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0")
                    .unwrap();
                loop {
                    let mut h = [0; 9];
                    peer.read_exact(&mut h).unwrap();
                    let n = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
                    peer.read_exact(&mut vec![0; n]).unwrap();
                    assert_ne!(h[3], 7);
                    if h[3] == 4 {
                        if h[4] == 1 {
                            break;
                        }
                        peer.write_all(b"\0\0\0\x04\x01\0\0\0\0").unwrap();
                    }
                }
            }
            "tls" | "https" => {
                let c =
                    rustls::ClientConnection::new(client.clone(), "localhost".try_into().unwrap())
                        .unwrap();
                let mut io = rustls::StreamOwned::new(c, &mut peer);
                if kind == "https" {
                    while io.conn.is_handshaking() {
                        io.conn.complete_io(io.sock).unwrap();
                    }
                    while !signal.established.load(SeqCst) {
                        std::thread::yield_now();
                    }
                    signal.sync();
                    print!("idle: ");
                    count::snapshot(&census);
                    request(&mut io, 1);
                } else {
                    io.write_all(&[42]).unwrap();
                    io.flush().unwrap();
                    while signal.received.load(SeqCst) != 1 {
                        std::thread::yield_now();
                    }
                }
                tls = Some(io);
            }
            _ => (),
        }
        signal.sync();
        print!("{core} {kind} {i}: ");
        let before = count::snapshot(&census);
        let mut warm = None;
        if let Some(mut io) = tls {
            let mut sent = 1;
            for pair in 0..16 {
                if pair == 1 {
                    signal.sync();
                    warm = Some(count::calls(&census));
                }
                for payload in [&[42][..], &[42; 16384][..]] {
                    if kind == "https" {
                        request(&mut io, payload.len());
                    } else {
                        io.write_all(payload).unwrap();
                        io.flush().unwrap();
                        sent += payload.len();
                        while signal.received.load(SeqCst) < sent {
                            std::thread::yield_now();
                        }
                    }
                }
            }
            if kind == "tls" {
                assert_eq!(signal.received.load(SeqCst), N + 1);
            }
            signal.sync();
            if kind == "https" {
                print!("bulk: ");
                count::snapshot(&census);
            }
        }
        count::end(census, before, warm);
        peers.push(peer);
    }
    std::process::exit(0);
}
