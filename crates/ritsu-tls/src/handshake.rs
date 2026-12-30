use crate::{
    stream::{handshake, oversized, tls_error, TlsStream},
    transport::Transport,
    wire::{Receiver, Sender, Side, Task},
};
use ritsu::io::AsyncWrite;
use rustls::{
    pki_types::ServerName,
    server::{Accepted, ClientHello},
    ClientConfig, ClientConnection, ServerConfig,
};
use std::{fmt, future::poll_fn, io, sync::Arc};

/// Opens client connections with a shared configuration.
#[derive(Clone)]
pub struct Connector {
    config: Arc<ClientConfig>,
}

/// Keys, resolvers and trust anchors are left out. Custom ones could print
/// anything.
fn describe(name: &str, alpn: &[Vec<u8>], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let alpn: Vec<_> = alpn.iter().map(|p| p.escape_ascii().to_string()).collect();
    f.debug_struct(name)
        .field("alpn", &alpn)
        .finish_non_exhaustive()
}

impl fmt::Debug for Connector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        describe("Connector", &self.config.alpn_protocols, f)
    }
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
    /// forever, so wrap the call in `ritsu::time::timeout`. Dropping the future
    /// drops the stream.
    pub async fn connect<S: Transport>(
        &self,
        name: ServerName<'static>,
        stream: S,
    ) -> io::Result<TlsStream<S>> {
        let conn = ClientConnection::new(self.config.clone(), name).map_err(tls_error)?;
        let (reader, writer) = stream.into_halves();
        handshake(Receiver::new(reader), Sender::new(writer), conn.into()).await
    }
}

/// Accepts server connections with a shared configuration.
#[derive(Clone)]
pub struct Acceptor {
    config: Arc<ServerConfig>,
}

impl fmt::Debug for Acceptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        describe("Acceptor", &self.config.alpn_protocols, f)
    }
}

impl Acceptor {
    /// Use this configuration for every connection.
    pub fn new(config: Arc<ServerConfig>) -> Self {
        Self { config }
    }

    /// Complete a server handshake. This does not wait until the client has
    /// taken its session tickets.
    ///
    /// Errors, alerts, timeouts and cancellation behave as in
    /// [`Connector::connect`]. A configuration that accepts early data is
    /// refused with `InvalidInput`, because replayable bytes need a separate
    /// interface.
    pub async fn accept<S: Transport>(&self, stream: S) -> io::Result<TlsStream<S>> {
        refuse_early_data(&self.config)?;
        #[cfg(not(ritsu_tls_idle))]
        {
            let accepting = Accepting::read(stream).await?;
            accepting.accept(self.config.clone()).await
        }
        // Keep setup-only state out of the long-lived application future.
        #[cfg(ritsu_tls_idle)]
        Box::pin(async {
            let accepting = Accepting::read(stream).await?;
            accepting.accept(self.config.clone()).await
        })
        .await
    }
}

/// A server connection that has received its `ClientHello` and waits for a
/// configuration. Dropping it closes the stream without an alert.
pub struct Accepting<S: Transport> {
    receiver: Receiver<S::Reader>,
    sender: Sender<S::Writer>,
    accepted: Accepted,
}

impl<S: Transport> fmt::Debug for Accepting<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Accepting")
            .field("client_hello", &self.accepted.client_hello())
            .finish_non_exhaustive()
    }
}

impl<S: Transport> Accepting<S> {
    /// Read the `ClientHello` without answering it. rustls bounds its size.
    /// Malformed input is answered with an alert and returned as `InvalidData`.
    ///
    /// Use a timeout, as for [`Connector::connect`]. Dropping the future drops
    /// the stream.
    pub async fn read(stream: S) -> io::Result<Self> {
        let (reader, writer) = stream.into_halves();
        let mut receiver = Receiver::new(reader);
        let mut sender = Sender::new(writer);
        let mut acceptor = rustls::server::Acceptor::default();
        loop {
            receiver.fill().await?;
            let Ok(count) = acceptor.read_tls(&mut receiver.input()) else {
                // The buffer is full without a complete message. rustls has no
                // alert for this, but nothing is encrypted yet.
                const DECODE_ERROR: [u8; 7] = [21, 3, 3, 0, 2, 2, 50];
                sender.buffer.extend(DECODE_ERROR);
                return Err(reject(&mut sender, oversized()).await);
            };
            receiver.consume(count);
            match acceptor.accept() {
                Ok(Some(accepted)) => {
                    return Ok(Self {
                        receiver,
                        sender,
                        accepted,
                    })
                }
                Ok(None) if count == 0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "peer closed the connection before its ClientHello",
                    ))
                }
                Ok(None) => (),
                Err((error, mut alert)) => {
                    // Writing to a vector cannot fail.
                    let _ = alert.write_all(&mut sender.buffer);
                    return Err(reject(&mut sender, error).await);
                }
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
            Ok(conn) => handshake(self.receiver, self.sender, conn.into()).await,
            Err((error, mut alert)) => {
                let _ = alert.write_all(&mut self.sender.buffer);
                Err(reject(&mut self.sender, error).await)
            }
        }
    }
}

/// Send the queued alert. The error matters more than a failure to do so.
async fn reject<W: AsyncWrite + 'static>(
    sender: &mut Sender<W>,
    error: rustls::Error,
) -> io::Error {
    sender.start(Task::Records);
    let _ = poll_fn(|cx| sender.poll_flush(cx, Side::Write)).await;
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
