//! What the idle check of the HTTP client sees of a Tokio socket.
#![cfg(unix)]
#[path = "../../ritsu-tls/tests/common/mod.rs"]
mod certificates;
use certificates::{name, Authority};
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_compat::FromTokio;
use ritsu_http::{
    proto::{Headers, Method},
    ClientConnection, ConnectionConfig, Error,
};
use ritsu_tls::{rustls, Connector, Unsplit};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};
use tokio::net::TcpStream;

const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

trait Blocking: Read + Write + Send {}
impl<T: Read + Write + Send> Blocking for T {}

/// What the server does after its first response.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Wait,
    /// Send a second response that nothing asked for.
    SendMore,
    Close,
}

/// A connected socket of Tokio and its peer.
type Pair<T> = fn() -> (T, Box<dyn Blocking>);

fn tcp() -> (TcpStream, Box<dyn Blocking>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let near = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let far = listener.accept().unwrap().0;
    // Without this the second response can wait for an acknowledgement of the first.
    far.set_nodelay(true).unwrap();
    near.set_nonblocking(true).unwrap();
    (TcpStream::from_std(near).unwrap(), Box::new(far))
}

fn unix() -> (tokio::net::UnixStream, Box<dyn Blocking>) {
    let (near, far) = std::os::unix::net::UnixStream::pair().unwrap();
    near.set_nonblocking(true).unwrap();
    (
        tokio::net::UnixStream::from_std(near).unwrap(),
        Box::new(far),
    )
}

/// A server on a thread of its own. It answers one request and then does as ordered.
fn server(
    socket: Box<dyn Blocking>,
    tls: Option<Arc<rustls::ServerConfig>>,
) -> (mpsc::SyncSender<Then>, mpsc::Receiver<()>) {
    let (order, orders) = mpsc::sync_channel(0);
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let mut stream: Box<dyn Blocking> = match tls {
            Some(config) => Box::new(rustls::StreamOwned::new(
                rustls::ServerConnection::new(config).unwrap(),
                socket,
            )),
            None => socket,
        };
        let mut request = [0; 512];
        assert!(stream.read(&mut request).unwrap() > 0);
        // The client has to wait for the response, so that Tokio records its readiness.
        thread::sleep(Duration::from_millis(30));
        stream.write_all(OK).unwrap();
        stream.flush().unwrap();
        let then = orders.recv().unwrap();
        if then == Then::SendMore {
            stream.write_all(OK).unwrap();
            stream.flush().unwrap();
        }
        let mut stream = (then != Then::Close).then_some(stream);
        if then != Then::Wait {
            thread::sleep(Duration::from_millis(20));
        }
        done.send(()).unwrap();
        // The second request of a client that kept the connection.
        if let (Then::Wait, Some(stream)) = (then, &mut stream) {
            if stream.read(&mut request).is_ok_and(|count| count > 0) {
                let _ = stream.write_all(OK).and_then(|()| stream.flush());
            }
        }
        let _ = orders.recv();
    });
    (order, finished)
}

/// Whether the client keeps the connection for a second request. A client that does not
/// refuses with `InvalidState`, before it writes.
async fn reuses(
    stream: impl AsyncRead + AsyncWrite,
    order: mpsc::SyncSender<Then>,
    finished: mpsc::Receiver<()>,
    then: Then,
) -> bool {
    let mut client = ClientConnection::new(stream, ConnectionConfig::default());
    let mut host = Headers::new();
    host.append("Host", "localhost").unwrap();
    client.send(&Method::Get, "/1", &host, b"").await.unwrap();
    assert_eq!(client.read_to_end(2).await.unwrap(), b"ok");
    order.send(then).unwrap();
    // Block, so that Tokio sees no event between the arrival and the check.
    finished.recv().unwrap();
    let second = client.send(&Method::Get, "/2", &host, b"").await;
    assert!(then != Then::Wait || matches!(second, Ok(_) | Err(Error::InvalidState(_))));
    !matches!(second, Err(Error::InvalidState(_)))
}

/// Plain and over TLS, with the socket in the given wrapper.
async fn both<T, S>(pair: Pair<T>, wrap: fn(T) -> S, then: Then) -> [bool; 2]
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (near, far) = pair();
    let (order, finished) = server(far, None);
    let plain = reuses(FromTokio::new(wrap(near)), order, finished, then).await;
    let ca = Authority::new();
    let (near, far) = pair();
    let (order, finished) = server(far, Some(Arc::new(ca.server("localhost"))));
    let stream = Connector::new(Arc::new(ca.client()))
        .connect(name("localhost"), Unsplit(FromTokio::new(wrap(near))))
        .await
        .unwrap();
    [plain, reuses(stream, order, finished, then).await]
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

fn results<T: 'static, S>(pair: Pair<T>, wrap: fn(T) -> S, then: Then) -> [[bool; 2]; 2]
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    [1, 2].map(|workers| on_tokio(workers, both(pair, wrap, then)))
}

#[test]
fn input_or_an_end_on_a_tokio_socket_prevents_reuse() {
    // Every case before the first assertion, so that a failure shows them all.
    let seen = [Then::SendMore, Then::Close].map(|then| {
        [
            results(tcp, |socket| socket, then),
            results(unix, |socket| socket, then),
        ]
    });
    assert_eq!(seen, [[[[false; 2]; 2]; 2]; 2]);
}

#[test]
fn an_empty_tokio_socket_is_reused() {
    assert_eq!(results(tcp, |socket| socket, Then::Wait), [[true; 2]; 2]);
    assert_eq!(results(unix, |socket| socket, Then::Wait), [[true; 2]; 2]);
}

#[test]
fn a_stream_that_cannot_be_asked_is_not_reused() {
    for then in [Then::Wait, Then::SendMore] {
        let seen = results(tcp, tokio::io::BufReader::new, then);
        assert_eq!(seen, [[false; 2]; 2]);
    }
}
