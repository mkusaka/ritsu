use ritsu::{
    io::{TcpListener, TcpStream},
    runtime::Spawner,
    sync::CancellationToken,
};
use ritsu_http::{Error, ServeConfig, ServeReport};
use std::{future::Future, io};

#[cfg(feature = "unstable-h2")]
pub use ritsu_http::requests::RequestExchange as Exchange;
#[cfg(feature = "unstable-h2")]
use ritsu_http::requests::{serve_requests, Protocol};
#[cfg(not(feature = "unstable-h2"))]
pub use ritsu_http::Exchange;

pub async fn serve<H, F>(
    listener: TcpListener,
    spawner: Spawner,
    config: ServeConfig,
    stop: CancellationToken,
    handler: H,
    mode: Option<String>,
) -> io::Result<ServeReport>
where
    H: Fn(Exchange<TcpStream>) -> F + Send + Sync + 'static,
    F: Future<Output = Result<(), Error>> + Send + 'static,
{
    #[cfg(feature = "unstable-h2")]
    {
        let protocol = match mode.as_deref() {
            None => Protocol::Http11,
            Some("--h2-prior-knowledge") => Protocol::H2,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let setup = move |io| async move { Ok((io, protocol)) };
        serve_requests(listener, spawner, config, stop, setup, handler).await
    }
    #[cfg(not(feature = "unstable-h2"))]
    {
        if mode.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "HTTP/2 requires unstable-h2",
            ));
        }
        ritsu_http::serve(listener, spawner, config, stop, handler).await
    }
}
