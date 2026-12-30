//! WebSocket over connections of `ritsu-http`. Requires the `http` feature.
//!
//! ```no_run
//! use ritsu::io::{AsyncRead, AsyncWrite};
//! use ritsu_http::{Error, Exchange, Scheme as HttpScheme};
//! use ritsu_ws::handshake::{OriginPolicy, Scheme, ServerOptions};
//! use ritsu_ws::{http, Config};
//!
//! fn same_origin(scheme: HttpScheme) -> OriginPolicy {
//!     OriginPolicy::SameOrigin(match scheme {
//!         HttpScheme::Http => Scheme::Http,
//!         HttpScheme::Https => Scheme::Https,
//!     })
//! }
//!
//! /// A handler for `ritsu_http::serve`.
//! async fn echo<S: AsyncRead + AsyncWrite>(exchange: Exchange<S>) -> Result<(), Error> {
//!     let mut options = ServerOptions::default();
//!     // Use the configured public scheme, not a request header.
//!     options.origin = same_origin(HttpScheme::Https);
//!     let Ok(mut socket) = http::accept(exchange, &options, Config::default()).await? else {
//!         return Ok(());
//!     };
//!     while let Some(message) = socket.recv().await? {
//!         socket.send(&message).await?;
//!     }
//!     Ok(())
//! }
//! ```
use crate::{
    frame::Role,
    handshake::{ClientRequest, Rejection, ServerOptions, UpgradeRequest},
    Config, Error, WebSocket,
};
use ritsu::{
    io::{AsyncRead, AsyncWrite},
    time::timeout_at,
};
use ritsu_http::{
    proto::{Headers, ResponseHead, Status},
    ClientConnection, Error as HttpError, Exchange, Response, Upgrade,
};
use std::{fmt, time::Instant};

/// Lets a handler use `?` on both kinds of errors.
impl From<Error> for HttpError {
    fn from(error: Error) -> Self {
        match error {
            Error::Io(error) => Self::Io(error),
            error => Self::other(error),
        }
    }
}

/// Answer the upgrade request of an exchange.
///
/// A refused request gets an ordinary response with the reason as text, and the
/// connection stays usable for HTTP. The inner error only reports this. The
/// outer one means that the connection failed or that `config` is unusable.
///
/// Take what else you need from the exchange first, such as its peer or its
/// shutdown token. HTTP timeouts end with the upgrade, and those of `config`
/// begin. Dropping the future ends the connection.
pub async fn accept<S: AsyncRead + AsyncWrite>(
    mut exchange: Exchange<S>,
    options: &ServerOptions,
    config: Config,
) -> Result<Result<WebSocket<S>, Rejection>, HttpError> {
    config.check()?;
    let request = exchange.request();
    let answer = options.respond(&UpgradeRequest::new(
        request.method.as_str(),
        &request.target,
        request.headers.iter(),
    ));
    let upgrade = match answer {
        Ok(upgrade) => upgrade,
        Err(rejection) => {
            let status = Status::new(rejection.status()).unwrap_or(Status::BAD_REQUEST);
            let mut response = Response::text(status, format!("{rejection}\n"));
            for (name, value) in rejection.headers() {
                response = response.header(name, value)?;
            }
            exchange.respond(response).await?;
            return Ok(Err(rejection));
        }
    };
    let headers = Headers::from_pairs(upgrade.headers())?;
    let (stream, early) = exchange.upgrade(headers).await?.into_parts();
    let socket = WebSocket::new(stream, Role::Server, config, early)?;
    Ok(Ok(socket.with_protocol(upgrade.protocol)))
}

/// An ordinary response to an upgrade request, such as a redirect or a demand
/// for authentication.
pub struct Refused<S> {
    /// The status and headers.
    pub head: ResponseHead,
    /// Reads the body of the response. It may be reusable afterwards.
    pub connection: Box<ClientConnection<S>>,
}

impl<S> fmt::Debug for Refused<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Refused")
            .field("status", &self.head.status)
            .finish_non_exhaustive()
    }
}

/// Upgrade a client connection.
///
/// [`Config::handshake_timeout`] limits the exchange in addition to the timeouts
/// of the connection. Dropping the future drops the connection. The inner error
/// returns it after a refusal. An answer that switches protocols incorrectly is
/// an outer error.
pub async fn connect<S: AsyncRead + AsyncWrite>(
    connection: ClientConnection<S>,
    request: &ClientRequest,
    config: Config,
) -> Result<Result<WebSocket<S>, Refused<S>>, HttpError> {
    config.check()?;
    let handshake = request.start().map_err(Error::from)?;
    // The connection writes this field itself.
    let own = |name: &str| !name.eq_ignore_ascii_case("connection");
    let headers = handshake.headers().filter(|(name, _)| own(name));
    let headers = Headers::from_pairs(headers)?;
    let limit = config.handshake_timeout;
    let end = limit.and_then(|limit| Instant::now().checked_add(limit));
    let answer = timeout_at(end, connection.upgrade(handshake.target(), &headers)).await;
    match answer.map_err(|_| Error::HandshakeTimeout)?? {
        Upgrade::Refused(head, connection) => Ok(Err(Refused { head, connection })),
        Upgrade::Accepted(head, upgraded) => {
            let protocol = handshake
                .check(head.status.code(), head.headers.iter())
                .map_err(Error::from)?;
            let (stream, early) = upgraded.into_parts();
            let socket = WebSocket::new(stream, Role::Client, config, early)?;
            Ok(Ok(socket.with_protocol(protocol)))
        }
    }
}
