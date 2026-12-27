//! TLS for the tests of hyper, with an authority of their own.
#![allow(dead_code)]
#[path = "../../../ritsu-tls/tests/common/mod.rs"]
mod certificates;
pub use certificates::{name, Authority};
use ritsu::{
    future::try_join,
    io::{PollRead, PollState, PollWrite, Stream},
};
use ritsu_tls::{Acceptor, Connector, TlsStream};
use std::{
    io,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

pub type Secure = TlsStream<Stream>;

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
        let stream = Stream::connect(addr).await?;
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
pub type Ended = Arc<Mutex<Option<End>>>;

/// Remembers the end of the input, which hyper does not always report.
pub struct Watched {
    stream: Secure,
    end: Ended,
}
impl Watched {
    fn new(stream: Secure) -> Self {
        let end = Ended::default();
        Self { stream, end }
    }
    pub fn end(&self) -> Ended {
        self.end.clone()
    }
}
impl PollRead for Watched {
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let result = self.stream.poll_read(state, cx, dst);
        match &result {
            Poll::Ready(Ok(0)) => *self.end.lock().unwrap() = Some(End::Clean),
            Poll::Ready(Err(e)) => *self.end.lock().unwrap() = Some(End::Failed(e.kind())),
            _ => (),
        }
        result
    }
}
impl PollWrite for Watched {
    fn poll_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.stream.poll_write(state, cx, src)
    }
    fn poll_write_vectored(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        src: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.stream.poll_write_vectored(state, cx, src)
    }
    fn poll_flush(&mut self, state: &mut PollState, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.stream.poll_flush(state, cx)
    }
    fn poll_close_write(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.stream.poll_close_write(state, cx)
    }
}
