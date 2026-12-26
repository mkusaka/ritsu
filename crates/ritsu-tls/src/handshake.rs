use crate::{
    stream::{tls_error, TlsStream},
    wire::Wire,
};
use ritsu::io::{AsyncRead, AsyncWrite};
use rustls::{pki_types::ServerName, ClientConfig, ClientConnection, ServerConfig};
use std::{io, sync::Arc};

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

fn refuse_early_data(config: &ServerConfig) -> io::Result<()> {
    if config.max_early_data_size != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "TLS early data is not supported",
        ));
    }
    Ok(())
}
