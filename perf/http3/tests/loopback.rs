#![forbid(unsafe_code)]

use bytes::{Buf, Bytes};
use quinn::{
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
    rustls, udp, Endpoint,
};
use ritsu::{
    io::{Async, PollState},
    runtime::Spawner,
    time::Timer,
};
use std::{
    fmt,
    future::Future,
    io::{self, IoSliceMut},
    net::{SocketAddr, UdpSocket},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::{Duration, Instant},
};

struct Workers(Spawner);
struct Alarm(Timer, bool);
struct Socket {
    io: Async<UdpSocket>,
    udp: udp::UdpSocketState,
    read: Mutex<PollState>,
}
type Wait = Pin<Box<dyn Future<Output = io::Result<()>> + Send + Sync>>;
struct Writable(Arc<Socket>, Option<Wait>);

macro_rules! debug_name {
    ($($t:ty),*) => {$(impl fmt::Debug for $t {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(stringify!($t)) }
    })*};
}
debug_name!(Workers, Alarm, Socket, Writable);

impl quinn::Runtime for Workers {
    fn spawn(&self, f: Pin<Box<dyn Future<Output = ()> + Send>>) {
        self.0.spawn(f).expect("driver admission").detach();
    }
    fn new_timer(&self, at: Instant) -> Pin<Box<dyn quinn::AsyncTimer>> {
        Box::pin(Alarm(Timer::at(at), false))
    }
    fn wrap_udp_socket(&self, socket: UdpSocket) -> io::Result<Arc<dyn quinn::AsyncUdpSocket>> {
        socket.set_nonblocking(true)?;
        Ok(Arc::new(Socket {
            udp: udp::UdpSocketState::new((&socket).into())?,
            io: Async::new(socket)?,
            read: Mutex::new(PollState::new()),
        }))
    }
}

impl quinn::AsyncTimer for Alarm {
    fn reset(mut self: Pin<&mut Self>, at: Instant) {
        self.0.set_at(at);
        self.1 = false;
    }
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if !self.1 {
            std::task::ready!(Pin::new(&mut self.0).poll(cx));
            self.1 = true;
        }
        Poll::Ready(())
    }
}

impl quinn::UdpPoller for Writable {
    fn poll_writable(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let Self(socket, wait) = self.get_mut();
        let future = wait.get_or_insert_with(|| {
            let socket = socket.clone();
            Box::pin(async move { socket.io.writable().await })
        });
        let result = std::task::ready!(future.as_mut().poll(cx));
        *wait = None;
        Poll::Ready(result)
    }
}

impl quinn::AsyncUdpSocket for Socket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn quinn::UdpPoller>> {
        Box::pin(Writable(self, None))
    }
    fn try_send(&self, tx: &udp::Transmit<'_>) -> io::Result<()> {
        self.udp.send(self.io.get_ref().into(), tx)
    }
    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [udp::RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.io
            .poll_read_with(&mut self.read.lock().unwrap(), cx, |s| {
                self.udp.recv(s.into(), bufs, meta)
            })
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.io.get_ref().local_addr()
    }
    fn max_transmit_segments(&self) -> usize {
        self.udp.max_gso_segments()
    }
    fn max_receive_segments(&self) -> usize {
        self.udp.gro_segments()
    }
    fn may_fragment(&self) -> bool {
        self.udp.may_fragment()
    }
}

fn body(seed: u8) -> Bytes {
    (0..1 << 20).map(|n| seed ^ (n as u8)).collect()
}

async fn exchange(tasks: Spawner) {
    let id = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cert = id.cert.der().clone();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(id.signing_key.serialize_der());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.clone()).unwrap();
    // Loopback only: ring has no post-quantum key exchange.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .unwrap();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let server =
        quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).unwrap()));
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let client = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls).unwrap()));
    let endpoint = |config| {
        Endpoint::new(
            Default::default(),
            config,
            UdpSocket::bind("127.0.0.1:0").unwrap(),
            Arc::new(Workers(tasks.clone())),
        )
        .unwrap()
    };
    let listener = endpoint(Some(server));
    let caller = endpoint(None);
    let addr = listener.local_addr().unwrap();
    let serving = tasks
        .spawn(async move {
            let conn = listener.accept().await.unwrap().await.unwrap();
            let mut h3 = h3::server::Connection::new(h3_quinn::Connection::new(conn))
                .await
                .unwrap();
            let (req, mut stream) = h3
                .accept()
                .await
                .unwrap()
                .unwrap()
                .resolve_request()
                .await
                .unwrap();
            assert_eq!(req.method(), http::Method::POST);
            let mut expected = body(1);
            while let Some(mut data) = stream.recv_data().await.unwrap() {
                let n = data.remaining();
                assert_eq!(data.copy_to_bytes(n), expected.split_to(n));
            }
            assert!(expected.is_empty());
            println!("server: POST 1048576 bytes verified, FIN");
            stream.send_response(http::Response::new(())).await.unwrap();
            stream.send_data(body(2)).await.unwrap();
            stream.finish().await.unwrap();
            drop(stream);
            assert!(h3.accept().await.unwrap().is_none());
            drop(h3);
            listener.wait_idle().await;
        })
        .unwrap();
    let conn = caller
        .connect_with(client, addr, "localhost")
        .unwrap()
        .await
        .unwrap();
    let (mut driver, mut sender) = h3::client::new(h3_quinn::Connection::new(conn))
        .await
        .unwrap();
    let req = http::Request::post("https://localhost/").body(()).unwrap();
    let mut stream = sender.send_request(req).await.unwrap();
    stream.send_data(body(1)).await.unwrap();
    stream.finish().await.unwrap();
    assert_eq!(stream.recv_response().await.unwrap().status(), 200);
    let mut expected = body(2);
    while let Some(mut data) = stream.recv_data().await.unwrap() {
        let n = data.remaining();
        assert_eq!(data.copy_to_bytes(n), expected.split_to(n));
    }
    assert!(expected.is_empty());
    println!("client: 200 1048576 bytes verified, FIN");
    drop(stream);
    driver.shutdown(0).await.unwrap();
    let end = driver.wait_idle().await;
    assert!(end.is_h3_no_error(), "{end:?}");
    drop((driver, sender));
    caller.wait_idle().await;
    serving.await.unwrap();
    println!("GOAWAY, H3_NO_ERROR, both endpoints idle");
}

#[test]
fn loopback() {
    assert!(quinn::default_runtime().is_none());
    let rt = ritsu::Runtime::new(2, 64).unwrap();
    let task = rt.spawn(exchange(rt.spawner())).unwrap();
    rt.block_on(ritsu::time::timeout(Duration::from_secs(30), task))
        .unwrap()
        .unwrap();
}
