//! An HTTPS client with hyper on Ritsu. It speaks HTTP/2 if the server does, and
//! HTTP/1.1 otherwise. Trust the system roots or a single supplied CA.
//!
//! cargo run -p ritsu-compat --features hyper --example https_client -- https://example.com/
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::{
    body::Incoming,
    client::conn::{http1, http2},
    header::HOST,
    rt::Executor,
    Request, Response, Uri,
};
use ritsu::{fs::FileSystem, io::TcpStream, time::timeout, Runtime};
use ritsu_compat::{Compat, HyperExecutor, HyperTimer};
use ritsu_tls::Connector;
use std::{error::Error, io::Write, sync::Arc, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
type Body = Empty<Bytes>;

/// One connection. Clone the sender of HTTP/2 to send requests side by side.
/// HTTP/1.1 takes the next request after the body of the last response.
enum Connection {
    Http1(http1::SendRequest<Body>),
    Http2(http2::SendRequest<Body>),
}

/// Create the connector once and share it. It keeps the TLS sessions, so that
/// later connections start faster.
fn tls() -> Result<Connector> {
    let mut config = if let Some(ca) = std::env::args_os().nth(2) {
        use ritsu_tls::rustls::{
            pki_types::{pem::PemObject, CertificateDer},
            RootCertStore,
        };
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_file(ca)?)?;
        ritsu_tls::client_config(roots)?
    } else {
        ritsu_tls::platform_client_config()?
    };
    // Without this no server chooses HTTP/2.
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Connector::new(Arc::new(config)))
}

async fn connect(tls: &Connector, uri: &Uri, executor: &HyperExecutor) -> Result<Connection> {
    let host = uri.host().ok_or("the URL has no host")?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = uri.port_u16().unwrap_or(443);
    let each = Duration::from_secs(5);
    let stream = TcpStream::connect_host(FileSystem::shared(), host, port, each).await?;
    stream.set_nodelay(true)?;
    let stream = tls.connect(host.to_owned().try_into()?, stream).await?;
    let h2 = stream.alpn_protocol() == Some(b"h2");
    let stream = Compat::new(stream);
    // The executor drives the connection until all senders are dropped.
    if h2 {
        let (sender, connection) = http2::Builder::new(executor.clone())
            .timer(HyperTimer)
            // Large downloads from far away need more than the default window.
            .adaptive_window(true)
            // Notice a dead connection, such as after a change of the network.
            .keep_alive_interval(Duration::from_secs(20))
            .handshake(stream)
            .await?;
        executor.execute(async move {
            if let Err(error) = connection.await {
                eprintln!("connection failed: {error}");
            }
        });
        Ok(Connection::Http2(sender))
    } else {
        let (sender, connection) = http1::handshake(stream).await?;
        executor.execute(async move {
            if let Err(error) = connection.await {
                eprintln!("connection failed: {error}");
            }
        });
        Ok(Connection::Http1(sender))
    }
}

impl Connection {
    async fn get(&mut self, uri: &Uri) -> Result<Response<Incoming>> {
        let authority = uri.authority().ok_or("the URL has no host")?;
        Ok(match self {
            // HTTP/2 takes the host from the URI.
            Self::Http2(sender) => {
                sender.ready().await?;
                let request = Request::get(uri).body(Body::new())?;
                sender.send_request(request).await?
            }
            // HTTP/1.1 sends only the path, and the host as a header.
            Self::Http1(sender) => {
                sender.ready().await?;
                let path = uri.path_and_query().map_or("/", |path| path.as_str());
                let request = Request::get(path).header(HOST, authority.as_str());
                sender.send_request(request.body(Body::new())?).await?
            }
        })
    }
}

async fn fetch(uri: Uri, executor: HyperExecutor) -> Result<()> {
    if uri.scheme_str() != Some("https") {
        return Err("only https URLs are supported".into());
    }
    let limit = Duration::from_secs(20);
    // A silent peer could delay these forever.
    let mut connection = timeout(limit, connect(&tls()?, &uri, &executor))
        .await
        .map_err(|_| "connecting timed out")??;
    let response = timeout(limit, connection.get(&uri))
        .await
        .map_err(|_| "no answer in time")??;
    eprintln!("{:?} {}", response.version(), response.status());
    // Take the body piece by piece, so that a large one never fills the memory.
    let mut body = response.into_body();
    while let Some(frame) = timeout(limit, body.frame())
        .await
        .map_err(|_| "the body stalled")?
    {
        if let Ok(data) = frame?.into_data() {
            std::io::stdout().write_all(&data)?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let Some(url) = std::env::args().nth(1) else {
        eprintln!("Usage: https_client https://HOST[:PORT]/ [trusted-ca.pem]");
        std::process::exit(2);
    };
    let runtime = Runtime::new(2, 256)?;
    // Dropping the last executor ends its connections.
    let executor = HyperExecutor::new(runtime.spawner());
    let task = runtime
        .spawn(fetch(url.parse()?, executor))
        .map_err(|_| "the runtime is full")?;
    runtime.block_on(task)?
}
