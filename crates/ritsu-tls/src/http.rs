//! TLS for the `ritsu-http` client.
//!
//! Run at most eight requests through body consumption, not just until
//! headers arrive. `buffered` retains results in input order, so return
//! lengths rather than keeping every body. [`HttpsConnector`] also accepts
//! plain HTTP; this example constructs only HTTPS URLs and disables redirects.
//!
//! ```
//! use ritsu::future::buffered;
//! use ritsu_http::{Client, ClientConfig, Error, TcpConnector};
//! use ritsu_tls::{http::HttpsConnector, rustls};
//!
//! async fn sizes(tls: rustls::ClientConfig) -> Vec<Result<usize, Error>> {
//!     let mut config = ClientConfig::default();
//!     config.max_redirects = 0;
//!     let client = Client::new(HttpsConnector::new(TcpConnector::new(), tls), config);
//!     let requests = (0..50).map(|i| {
//!         let client = &client;
//!         async move {
//!             let mut response = client.get(&format!("https://example.org/{i}")).await?;
//!             Ok(response.read_to_end(1 << 20).await?.len())
//!         }
//!     });
//!     buffered(requests, 8.try_into().unwrap()).await
//! }
//! ```
//!
//! A server needs nothing from here. Run [`Acceptor::accept`] in the setup
//! function of `ritsu_http::serve_with`, which also bounds its time.
//!
//! [`Acceptor::accept`]: crate::Acceptor::accept
use crate::{Connector, TlsStream, Transport};
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_http::{Connect, Origin, Scheme, TcpConnector, Url};
use rustls::{pki_types::ServerName, ClientConfig};
use std::{fmt, io, sync::Arc};

/// Opens plain streams for http origins and TLS streams for https origins.
///
/// The certificate must be valid for the host of the origin, which is also
/// sent as SNI unless it is an address. The client pools connections by
/// origin, so the two schemes never share one.
#[derive(Clone)]
pub struct HttpsConnector<C = TcpConnector> {
    transport: C,
    tls: Connector,
}

impl<C> fmt::Debug for HttpsConnector<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpsConnector")
            .field("tls", &self.tls)
            .finish_non_exhaustive()
    }
}

impl<C> HttpsConnector<C> {
    /// Secure the streams of `transport`. Its connector is asked for an http
    /// origin with the host and port of the https one.
    ///
    /// This replaces the ALPN offers of the configuration by `http/1.1`, the
    /// only version the client speaks.
    pub fn new(transport: C, mut config: ClientConfig) -> Self {
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Self {
            transport,
            tls: Connector::new(Arc::new(config)),
        }
    }
}

impl<C: Connect> Connect for HttpsConnector<C>
where
    C::Stream: Transport + AsyncRead + AsyncWrite,
{
    type Stream = HttpsStream<C::Stream>;

    /// Dropping the future closes the stream. The client bounds the time for
    /// the connection and the handshake together by its `connect_timeout`.
    async fn connect(&self, origin: &Origin) -> io::Result<Self::Stream> {
        if origin.scheme() == Scheme::Http {
            let stream = self.transport.connect(origin).await?;
            return Ok(HttpsStream::Plain(stream));
        }
        let invalid = |e| io::Error::new(io::ErrorKind::InvalidInput, e);
        let host = origin.host();
        let address = host.trim_start_matches('[').trim_end_matches(']');
        let name = ServerName::try_from(address.to_owned())
            .map_err(|e| invalid(Box::<dyn std::error::Error + Send + Sync>::from(e)))?;
        let plain = Url::parse(&format!("http://{host}:{}/", origin.port()))
            .map_err(|e| invalid(e.into()))?;
        let stream = self.transport.connect(plain.origin()).await?;
        let stream = self.tls.connect(name, stream).await?;
        Ok(HttpsStream::Tls(Box::new(stream)))
    }
}

/// A stream from [`HttpsConnector`].
#[derive(Debug)]
pub enum HttpsStream<S: Transport> {
    /// For an http origin.
    Plain(S),
    /// For an https origin.
    Tls(Box<TlsStream<S>>),
}

impl<S: Transport + AsyncRead + AsyncWrite> AsyncRead for HttpsStream<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(dst).await,
            Self::Tls(stream) => stream.read(dst).await,
        }
    }
    async fn read_append<'a>(
        &'a mut self,
        dst: &'a mut Vec<u8>,
        limit: usize,
    ) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read_append(dst, limit).await,
            Self::Tls(stream) => stream.read_append(dst, limit).await,
        }
    }
}

impl<S: Transport + AsyncRead + AsyncWrite> AsyncWrite for HttpsStream<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(src).await,
            Self::Tls(stream) => stream.write(src).await,
        }
    }
    async fn write_vectored<'a>(&'a mut self, parts: &'a [io::IoSlice<'a>]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write_vectored(parts).await,
            Self::Tls(stream) => stream.write_vectored(parts).await,
        }
    }
    fn is_write_vectored(&self) -> bool {
        match self {
            Self::Plain(stream) => stream.is_write_vectored(),
            Self::Tls(stream) => stream.is_write_vectored(),
        }
    }
    async fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush().await,
            Self::Tls(stream) => stream.flush().await,
        }
    }
    async fn close_write(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.close_write().await,
            Self::Tls(stream) => stream.close_write().await,
        }
    }
}
