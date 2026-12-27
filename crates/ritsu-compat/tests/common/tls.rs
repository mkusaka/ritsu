//! TLS for the tests of hyper, with an authority of their own.
#![allow(dead_code)]
#[path = "../../../ritsu-tls/tests/common/mod.rs"]
mod certificates;
pub use certificates::{name, Authority};
use ritsu::{
    future::try_join,
    io::{PollRead, PollState, PollWrite, TcpStream},
};
use ritsu_tls::{Acceptor, Connector, TlsStream};
use std::{
    future::poll_fn,
    io,
    sync::{Arc, Mutex},
    task::{ready, Context, Poll},
};

pub type Secure = TlsStream<TcpStream>;

fn offers(names: &[&str]) -> Vec<Vec<u8>> {
    names.iter().map(|name| name.as_bytes().to_vec()).collect()
}
/// A server that speaks these protocols, the preferred one first.
pub fn acceptor(ca: &Authority, protocols: &[&str]) -> Acceptor {
    let mut config = ca.server("localhost");
    config.alpn_protocols = offers(protocols);
    Acceptor::new(Arc::new(config))
}
pub fn connector(ca: &Authority, protocols: &[&str]) -> Connector {
    let mut config = ca.client();
    config.alpn_protocols = offers(protocols);
    Connector::new(Arc::new(config))
}
/// The client and the server of a new connection, for HTTP/2.
pub async fn secure() -> (Watched, Watched) {
    let ca = Authority::new();
    let (listener, addr) = super::bind();
    let accept = async {
        let (stream, _) = listener.accept().await?;
        acceptor(&ca, &["h2"]).accept(stream).await
    };
    let connect = async {
        let stream = TcpStream::connect(addr).await?;
        connector(&ca, &["h2"])
            .connect(name("localhost"), stream)
            .await
    };
    let (client, server) = try_join(connect, accept).await.unwrap();
    (Watched::new(client), Watched::new(server))
}

/// How the input of a stream ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// The peer sent close_notify.
    Clean,
    Failed(io::ErrorKind),
}

/// Shares its stream with the test. hyper may leave a connection before it has
/// read the end of the input.
pub struct Watched {
    shared: Arc<Mutex<Shared>>,
}
struct Shared {
    stream: Secure,
    end: Option<End>,
}
/// What is left of a [`Watched`] stream.
pub struct Rest(Arc<Mutex<Shared>>);
impl Rest {
    /// Read to the end, after hyper has dropped the connection.
    pub async fn end(&self) -> End {
        let mut state = PollState::new();
        let mut piece = [0; 1024];
        poll_fn(|cx| {
            let mut shared = self.0.lock().unwrap();
            while shared.end.is_none() {
                let _ = ready!(shared.poll_read(&mut state, cx, &mut piece));
            }
            Poll::Ready(shared.end.unwrap())
        })
        .await
    }
}
impl Shared {
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let result = ready!(self.stream.poll_read(state, cx, dst));
        match &result {
            Ok(0) => self.end = Some(End::Clean),
            Ok(_) => (),
            Err(e) => self.end = Some(End::Failed(e.kind())),
        }
        Poll::Ready(result)
    }
}
impl Watched {
    fn new(stream: Secure) -> Self {
        let shared = Shared { stream, end: None };
        Self {
            shared: Arc::new(Mutex::new(shared)),
        }
    }
    pub fn rest(&self) -> Rest {
        Rest(self.shared.clone())
    }
}
impl PollRead for Watched {
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        self.shared.lock().unwrap().poll_read(state, cx, dst)
    }
}
impl PollWrite for Watched {
    fn poll_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.shared
            .lock()
            .unwrap()
            .stream
            .poll_write(state, cx, src)
    }
    fn poll_write_vectored(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.shared
            .lock()
            .unwrap()
            .stream
            .poll_write_vectored(state, cx, src)
    }
    fn poll_flush(&mut self, state: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.shared.lock().unwrap().stream.poll_flush(state, cx)
    }
    fn poll_close_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.shared
            .lock()
            .unwrap()
            .stream
            .poll_close_write(state, cx)
    }
}
