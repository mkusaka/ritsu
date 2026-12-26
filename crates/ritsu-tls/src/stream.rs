use crate::wire::Wire;
use ritsu::io::{AsyncRead, AsyncWrite, Transfer};
use rustls::{pki_types::CertificateDer, Connection, HandshakeKind, ProtocolVersion};
use std::{
    fmt,
    future::poll_fn,
    io::{self, Read, Write},
    task::{ready, Context, Poll},
};

/// An established TLS connection over the byte stream `S`.
///
/// # Buffering
///
/// [`write`](Self::write) encrypts, hands the records to the inner stream and
/// returns without waiting for a slow peer. Records the inner stream did not
/// take yet are sent by the next write, read, flush or shutdown. Request and
/// response protocols therefore progress without a flush. Call
/// [`flush`](Self::flush) before waiting for anything other than this stream,
/// and [`shutdown`](Self::shutdown) before dropping it. Dropping it earlier
/// can discard the end of an accepted write and always looks truncated.
///
/// A new write waits until all earlier records are sent. This bounds output to
/// one batch of about 64 KiB. Input is bounded by one 18 KiB buffer plus what
/// rustls needs to assemble and decrypt a record or handshake message.
///
/// # Cancellation
///
/// Every method may be dropped at any await point.
///
/// - A dropped write accepted none of its bytes. Repeating it cannot duplicate
///   plaintext, so `Transfer` and `CopyState` can resume on this stream.
/// - Records are sent by an operation stored in this value, not in the future.
///   The next call resumes it. Records are never torn, repeated or reordered,
///   even if the inner write suspends after unreported progress.
/// - A dropped read loses no plaintext. A later read returns it. Ciphertext is recorded in the same poll
///   in which the inner stream delivers it. The inner stream must not consume
///   bytes and then suspend, which holds for the streams in `ritsu::io`. If one
///   does, decryption fails. It never yields altered plaintext.
///
/// # Direction
///
/// A read first sends any remaining records. If the peer never reads them,
/// that read waits, like the unfinished `write_all` on a plain socket would.
pub struct TlsStream<S> {
    pub(crate) wire: Wire<S>,
    pub(crate) conn: Connection,
    failure: Option<rustls::Error>,
    closed: bool,
}

impl<S> fmt::Debug for TlsStream<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsStream")
            .field("protocol", &self.conn.protocol_version())
            .field("failure", &self.failure)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

pub(crate) fn tls_error(error: rustls::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

impl<S: AsyncRead + AsyncWrite + 'static> TlsStream<S> {
    pub(crate) fn new(wire: Wire<S>, conn: Connection) -> Self {
        Self {
            wire,
            conn,
            failure: None,
            closed: false,
        }
    }

    pub(crate) async fn handshake(&mut self) -> io::Result<()> {
        loop {
            // This also sends an alert queued by a failure.
            let sent = self.flush().await;
            if let Some(error) = &self.failure {
                return Err(tls_error(error.clone()));
            }
            sent?;
            if !self.conn.is_handshaking() {
                return Ok(());
            }
            if self.process().await? == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "peer closed the connection during the TLS handshake",
                ));
            }
        }
    }

    /// Feed one batch of ciphertext to rustls. Zero means EOF.
    async fn process(&mut self) -> io::Result<usize> {
        let mut input = self.wire.receive().await?;
        let count = self.conn.read_tls(&mut input)?;
        self.wire.consume(count);
        if let Err(error) = self.conn.process_new_packets() {
            self.failure = Some(error);
        }
        Ok(count)
    }

    fn poll_drain(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            ready!(self.wire.poll_idle(cx));
            self.wire.check()?;
            if !self.conn.wants_write() {
                return Poll::Ready(Ok(()));
            }
            let conn = &mut self.conn;
            self.wire.start(|buffer| {
                while conn.wants_write() {
                    conn.write_tls(buffer)?;
                }
                Ok(())
            })?;
        }
    }

    /// Send what the inner stream takes now. Never suspends. A failure is
    /// kept and returned by the next operation that sends.
    async fn push(&mut self) {
        poll_fn(|cx| {
            if self.wire.poll_idle(cx).is_ready() && !self.wire.failed() {
                let _ = self.poll_drain(cx).map_err(|e| self.wire.fail(e));
            }
            Poll::Ready(())
        })
        .await
    }

    /// Read decrypted bytes. Zero on a nonempty buffer means that the peer
    /// sent `close_notify`. A connection that ends without it is reported as
    /// `UnexpectedEof`, since an attacker may have truncated it. A protocol
    /// error is reported as `InvalidData` after all earlier plaintext.
    ///
    /// Dropping the future loses no plaintext.
    pub async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        loop {
            ritsu::coop::checkpoint().await;
            // Buffered plaintext must not hold back an unfinished write.
            self.push().await;
            match self.conn.reader().read(dst) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                result => return result,
            }
            if let Some(error) = self.failure.clone() {
                return Err(tls_error(error));
            }
            // A peer may answer and then stop reading. Its answer is still
            // readable, so leave a send failure to the next write.
            poll_fn(|cx| {
                self.poll_drain(cx)
                    .map(|result| result.unwrap_or_else(|e| self.wire.fail(e)))
            })
            .await;
            self.process().await?;
            if self.failure.is_some() {
                // Best effort. The error matters more than its alert.
                self.push().await;
            }
        }
    }

    /// Encrypt a prefix of `src` and return its length. This waits only for
    /// records of earlier calls. See [`TlsStream`] for when records are sent.
    ///
    /// Dropping the future before it completes accepts no bytes.
    pub async fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        if src.is_empty() {
            return Ok(0);
        }
        ritsu::coop::checkpoint().await;
        self.writable()?;
        self.flush().await?;
        // Nothing below suspends, so acceptance and completion coincide.
        let count = self.conn.writer().write(src)?;
        self.push().await;
        Ok(count)
    }

    fn writable(&self) -> io::Result<()> {
        if let Some(error) = &self.failure {
            return Err(tls_error(error.clone()));
        }
        if self.closed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "write after TLS shutdown",
            ));
        }
        Ok(())
    }

    /// Wait until the inner stream has taken every pending record.
    ///
    /// Dropping the future keeps the rest pending. Call it again to resume.
    pub async fn flush(&mut self) -> io::Result<()> {
        poll_fn(|cx| self.poll_drain(cx)).await
    }

    /// Send `close_notify` after all pending records. Later writes fail with
    /// `BrokenPipe`. The peer may continue to send, so reads still work. The
    /// inner stream stays open until this value is dropped.
    ///
    /// Writing ends even if the future is dropped. Call it again to resume.
    pub async fn shutdown(&mut self) -> io::Result<()> {
        if !self.closed {
            self.closed = true;
            self.conn.send_close_notify();
        }
        self.flush().await
    }

    /// Fill the slice or report early EOF. Use `Transfer` to keep progress
    /// across cancellation.
    pub async fn read_exact(&mut self, dst: &mut [u8]) -> io::Result<()> {
        Transfer::new(dst).read_exact(self).await
    }

    /// Write the whole slice without a final flush. Cancellation may leave an
    /// accepted prefix. `Transfer` retains its exact length.
    pub async fn write_all(&mut self, src: &[u8]) -> io::Result<()> {
        Transfer::new(src).write_all(self).await
    }

    /// The application protocol selected by ALPN, if both sides offered one.
    /// Set the offers in `alpn_protocols` of either configuration.
    pub fn alpn_protocol(&self) -> Option<&[u8]> {
        self.conn.alpn_protocol()
    }

    /// The peer's certificate chain, starting with its own certificate. A
    /// server only has one if its configuration requests client certificates.
    pub fn peer_certificates(&self) -> Option<&[CertificateDer<'static>]> {
        self.conn.peer_certificates()
    }

    /// The host name that a client requested by SNI. Always `None` on the
    /// client side.
    pub fn server_name(&self) -> Option<&str> {
        match &self.conn {
            Connection::Server(conn) => conn.server_name(),
            Connection::Client(_) => None,
        }
    }

    /// The negotiated TLS version.
    pub fn protocol_version(&self) -> Option<ProtocolVersion> {
        self.conn.protocol_version()
    }

    /// Whether the handshake was full or resumed an earlier session.
    ///
    /// Connections resume if they share a configuration, since it holds the
    /// session cache. With TLS 1.3 the client learns its tickets from reads
    /// after the handshake.
    pub fn handshake_kind(&self) -> Option<HandshakeKind> {
        self.conn.handshake_kind()
    }

    /// The inner stream, or `None` while records are being sent. It is always
    /// available after a completed flush or shutdown.
    pub fn get_ref(&self) -> Option<&S> {
        self.wire.get_ref()
    }
}

impl<S: AsyncRead + AsyncWrite + 'static> AsyncRead for TlsStream<S> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        Self::read(self, dst).await
    }
}

impl<S: AsyncRead + AsyncWrite + 'static> AsyncWrite for TlsStream<S> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        Self::write(self, src).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        Self::flush(self).await
    }
    /// Sends `close_notify` like [`TlsStream::shutdown`].
    async fn close_write(&mut self) -> io::Result<()> {
        self.shutdown().await
    }
}
