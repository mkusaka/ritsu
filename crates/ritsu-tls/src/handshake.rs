use crate::{
    stream::{tls_error, TlsStream},
    wire::Wire,
};
use ritsu::io::{AsyncRead, AsyncWrite};
use rustls::{
    pki_types::ServerName,
    server::{Accepted, AcceptedAlert, ClientHello},
    ClientConfig, ClientConnection, ServerConfig,
};
use std::{future::poll_fn, io, sync::Arc};

/// Opens client connections with a shared configuration.
#[derive(Clone, Debug)]
pub struct Connector {
    config: Arc<ClientConfig>,
}

impl Connector {
    /// Use this configuration for every connection.
    pub fn new(config: Arc<ClientConfig>) -> Self {
        Self { config }
    }

    /// Complete a client handshake. The certificate must be valid for `name`,
    /// which is also sent as SNI unless it is an address or the configuration
    /// disables it.
    ///
    /// TLS failures are `InvalidData` errors that wrap a [`rustls::Error`].
    /// The alert is sent before returning. A silent peer can delay this
    /// forever, so wrap the call in `ritsu::io::timeout`. Dropping the future
    /// drops the stream.
    pub async fn connect<S: AsyncRead + AsyncWrite + 'static>(
        &self,
        name: ServerName<'static>,
        stream: S,
    ) -> io::Result<TlsStream<S>> {
        let conn = ClientConnection::new(self.config.clone(), name).map_err(tls_error)?;
        let mut stream = TlsStream::new(Wire::new(stream), conn.into());
        stream.handshake().await?;
        Ok(stream)
    }
}

/// Accepts server connections with a shared configuration.
#[derive(Clone, Debug)]
pub struct Acceptor {
    config: Arc<ServerConfig>,
}

impl Acceptor {
    /// Use this configuration for every connection.
    pub fn new(config: Arc<ServerConfig>) -> Self {
        Self { config }
    }

    /// Complete a server handshake, including its session tickets. Tickets
    /// take a few hundred bytes. If the stream buffers less than that, this
    /// waits until the client reads.
    ///
    /// Errors, alerts, timeouts and cancellation behave as in
    /// [`Connector::connect`]. A configuration that accepts early data is
    /// refused with `InvalidInput`, because replayable bytes need a separate
    /// interface.
    pub async fn accept<S: AsyncRead + AsyncWrite + 'static>(
        &self,
        stream: S,
    ) -> io::Result<TlsStream<S>> {
        refuse_early_data(&self.config)?;
        let conn = rustls::ServerConnection::new(self.config.clone()).map_err(tls_error)?;
        let mut stream = TlsStream::new(Wire::new(stream), conn.into());
        stream.handshake().await?;
        Ok(stream)
    }
}

/// A server connection that has received its `ClientHello` and waits for a
/// configuration. Dropping it closes the stream without an alert.
pub struct Accepting<S> {
    wire: Wire<S>,
    accepted: Accepted,
}

impl<S> std::fmt::Debug for Accepting<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Accepting")
            .field("client_hello", &self.accepted.client_hello())
            .finish_non_exhaustive()
    }
}

impl<S: AsyncRead + AsyncWrite + 'static> Accepting<S> {
    /// Read the `ClientHello` without answering it. rustls bounds its size.
    /// Malformed input is answered with an alert and returned as `InvalidData`.
    ///
    /// Use a timeout, as for [`Connector::connect`]. Dropping the future drops
    /// the stream.
    pub async fn read(stream: S) -> io::Result<Self> {
        let mut wire = Wire::new(stream);
        let mut acceptor = rustls::server::Acceptor::default();
        loop {
            let mut input = wire.receive().await?;
            let count = acceptor.read_tls(&mut input)?;
            wire.consume(count);
            match acceptor.accept() {
                Ok(Some(accepted)) => return Ok(Self { wire, accepted }),
                Ok(None) if count == 0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "peer closed the connection before its ClientHello",
                    ))
                }
                Ok(None) => (),
                Err(rejection) => return Err(reject(&mut wire, rejection).await),
            }
        }
    }

    /// What the client asked for, such as its SNI host name and ALPN offers.
    /// None of it is authenticated yet.
    pub fn client_hello(&self) -> ClientHello<'_> {
        self.accepted.client_hello()
    }

    /// Continue as [`Acceptor::accept`] with the chosen configuration.
    pub async fn accept(mut self, config: Arc<ServerConfig>) -> io::Result<TlsStream<S>> {
        refuse_early_data(&config)?;
        match self.accepted.into_connection(config) {
            Ok(conn) => {
                let mut stream = TlsStream::new(self.wire, conn.into());
                stream.handshake().await?;
                Ok(stream)
            }
            Err(rejection) => Err(reject(&mut self.wire, rejection).await),
        }
    }
}

/// Send the alert. The handshake error matters more than a failure to do so.
async fn reject<S: AsyncRead + AsyncWrite + 'static>(
    wire: &mut Wire<S>,
    (error, mut alert): (rustls::Error, AcceptedAlert),
) -> io::Error {
    if wire.start(|buffer| alert.write_all(buffer)).is_ok() {
        poll_fn(|cx| wire.poll_idle(cx)).await;
    }
    tls_error(error)
}

fn refuse_early_data(config: &ServerConfig) -> io::Result<()> {
    if config.max_early_data_size != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "TLS early data is not supported",
        ));
    }
    Ok(())
}
