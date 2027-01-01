//! What the idle check of the HTTP client sees of a Tokio socket.
#[path = "../../ritsu-tls/tests/common/mod.rs"]
mod certificates;
use certificates::{name, Authority};
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_compat::FromTokio;
use ritsu_http::{
    proto::{Headers, Method},
    ClientConnection, ConnectionConfig,
};
use ritsu_tls::{rustls, Connector, Unsplit};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener},
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};
use tokio::net::TcpStream;

const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

trait Blocking: Read + Write + Send {}
impl<T: Read + Write + Send> Blocking for T {}

/// A server on a thread of its own. It answers one request and then, on request,
/// sends a second response that nothing asked for.
fn server(
    tls: Option<Arc<rustls::ServerConfig>>,
) -> (SocketAddr, mpsc::SyncSender<bool>, mpsc::Receiver<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (order, orders) = mpsc::sync_channel(0);
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let socket = listener.accept().unwrap().0;
        // Without this the second response can wait for an acknowledgement of the first.
        socket.set_nodelay(true).unwrap();
        let mut stream: Box<dyn Blocking> = match tls {
            Some(config) => Box::new(rustls::StreamOwned::new(
                rustls::ServerConnection::new(config).unwrap(),
                socket,
            )),
            None => Box::new(socket),
        };
        let mut request = [0; 512];
        assert!(stream.read(&mut request).unwrap() > 0);
        // The client has to wait for the response, so that Tokio records its readiness.
        thread::sleep(Duration::from_millis(30));
        stream.write_all(OK).unwrap();
        stream.flush().unwrap();
        let surplus = orders.recv().unwrap();
        if surplus {
            stream.write_all(OK).unwrap();
            stream.flush().unwrap();
            thread::sleep(Duration::from_millis(20));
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
    // Block, so that Tokio sees no event between the arrival and the check.
    finished.recv().unwrap();
    client.send(&Method::Get, "/2", &host, b"").await.is_ok()
}

/// Plain and over TLS, with the socket in the given wrapper.
async fn both<S>(wrap: fn(TcpStream) -> S, surplus: bool) -> [bool; 2]
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (address, order, finished) = server(None);
    let stream = FromTokio::new(wrap(TcpStream::connect(address).await.unwrap()));
    let plain = reuses(stream, order, finished, surplus).await;
    let ca = Authority::new();
    let (address, order, finished) = server(Some(Arc::new(ca.server("localhost"))));
    let stream = FromTokio::new(wrap(TcpStream::connect(address).await.unwrap()));
    let stream = Connector::new(Arc::new(ca.client()))
        .connect(name("localhost"), Unsplit(stream))
        .await
        .unwrap();
    [plain, reuses(stream, order, finished, surplus).await]
}

fn on_tokio<T: Send + 'static>(
    workers: usize,
    test: impl std::future::Future<Output = T> + Send + 'static,
) -> T {
    let mut builder = if workers == 1 {
        tokio::runtime::Builder::new_current_thread()
    } else {
        tokio::runtime::Builder::new_multi_thread()
    };
    let runtime = builder
        .worker_threads(workers)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async { tokio::spawn(test).await.unwrap() })
}

// Each result is plain and TLS, on one worker and on two.

#[test]
fn input_on_a_tokio_socket_prevents_reuse() {
    let seen = [1, 2].map(|workers| on_tokio(workers, both(|socket| socket, true)));
    assert_eq!(seen, [[false; 2]; 2]);
}

#[test]
fn an_empty_tokio_socket_is_reused() {
    let seen = [1, 2].map(|workers| on_tokio(workers, both(|socket| socket, false)));
    assert_eq!(seen, [[true; 2]; 2]);
}

#[test]
fn a_stream_that_cannot_be_asked_is_not_reused() {
    for surplus in [false, true] {
        let seen =
            [1, 2].map(|workers| on_tokio(workers, both(tokio::io::BufReader::new, surplus)));
        assert_eq!(seen, [[false; 2]; 2], "surplus {surplus}");
    }
}
