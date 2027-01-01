//! The idle check of the HTTP client on a stream of the new core, which may answer a read
//! from its record of readiness.
#![cfg(unix)]
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_core_proto::{net::TcpStream, runtime::Builder};
use ritsu_http::{
    proto::{Headers, Method},
    ClientConnection, ConnectionConfig,
};
use ritsu_tls::{rustls, Connector};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener},
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

#[path = "../../ritsu-tls/tests/common/mod.rs"]
mod tls;

const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

trait Blocking: Read + Write + Send {}
impl<T: Read + Write + Send> Blocking for T {}

/// A server on a thread of its own. It answers one request and then, on request,
/// sends a second response that nothing asked for.
fn server(
    config: Option<Arc<rustls::ServerConfig>>,
) -> (SocketAddr, mpsc::SyncSender<bool>, mpsc::Receiver<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (order, orders) = mpsc::sync_channel(0);
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let socket = listener.accept().unwrap().0;
        // Without this the second response can wait for an acknowledgement of the first.
        socket.set_nodelay(true).unwrap();
        let mut stream: Box<dyn Blocking> = match config {
            Some(config) => Box::new(rustls::StreamOwned::new(
                rustls::ServerConnection::new(config).unwrap(),
                socket,
            )),
            None => Box::new(socket),
        };
        let mut request = [0; 512];
        assert!(stream.read(&mut request).unwrap() > 0);
        // The client has to wait for the response, so that it records its readiness.
        thread::sleep(Duration::from_millis(30));
        stream.write_all(OK).unwrap();
        stream.flush().unwrap();
        let surplus = orders.recv().unwrap();
        if surplus {
            stream.write_all(OK).unwrap();
            stream.flush().unwrap();
            // Long enough for loopback. After some milliseconds the event is collected.
            thread::sleep(Duration::from_millis(1));
        }
        done.send(()).unwrap();
        // The second request of a client that kept the connection.
        if !surplus && stream.read(&mut request).is_ok_and(|count| count > 0) {
            let _ = stream.write_all(OK).and_then(|()| stream.flush());
        }
        let _ = orders.recv();
    });
    (address, order, finished)
}

/// Whether the client sends a second request on the connection.
async fn reuses(
    stream: impl AsyncRead + AsyncWrite,
    order: mpsc::SyncSender<bool>,
    finished: mpsc::Receiver<()>,
    surplus: bool,
) -> bool {
    let mut client = ClientConnection::new(stream, ConnectionConfig::default());
    let mut host = Headers::new();
    host.append("Host", "localhost").unwrap();
    client.send(&Method::Get, "/1", &host, b"").await.unwrap();
    assert_eq!(client.read_to_end(2).await.unwrap(), b"ok");
    order.send(surplus).unwrap();
    // Block the worker, so that it collects no event before the check.
    finished.recv().unwrap();
    client.send(&Method::Get, "/2", &host, b"").await.is_ok()
}

/// One worker, plain and over TLS.
fn both(owned: bool, surplus: bool) -> [bool; 2] {
    let builder = Builder::new(1);
    #[cfg(ritsu_candidate_soak)]
    let builder = builder.replacement_candidate(owned);
    let _ = owned;
    let runtime = builder.build().unwrap();
    let task = runtime.spawn(async move {
        let connect =
            |address| TcpStream::from_std(std::net::TcpStream::connect(address).unwrap()).unwrap();
        let (address, order, finished) = server(None);
        let plain = reuses(connect(address), order, finished, surplus).await;
        let ca = tls::Authority::new();
        let (address, order, finished) = server(Some(Arc::new(ca.server("localhost"))));
        let stream = Connector::new(Arc::new(ca.client()))
            .connect(tls::name("localhost"), connect(address).into_split())
            .await
            .unwrap();
        [plain, reuses(stream, order, finished, surplus).await]
    });
    runtime.block_on(task).unwrap()
}

/// Shared queues. Built as the core soak is for the candidate, also a queue for each worker:
/// `RUSTFLAGS="--cfg ritsu_candidate_soak"` with `--features ritsu-core-proto/replacement-candidate`.
const LAYOUTS: &[bool] = if cfg!(ritsu_candidate_soak) {
    &[false, true]
} else {
    &[false]
};

#[test]
fn input_that_has_arrived_prevents_reuse() {
    for &owned in LAYOUTS {
        assert_eq!(both(owned, true), [false; 2], "owned {owned}");
    }
}

#[test]
fn an_empty_stream_is_reused() {
    for &owned in LAYOUTS {
        assert_eq!(both(owned, false), [true; 2], "owned {owned}");
    }
}
