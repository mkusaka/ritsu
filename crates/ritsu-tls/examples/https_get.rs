//! Fetch `/` from a public host and print the response.
//!
//! cargo run -p ritsu-tls --features webpki-roots --example https_get -- example.com
use ritsu::{
    fs::FileSystem,
    io::{timeout, Stream},
    LocalExecutor,
};
use ritsu_tls::{rustls::pki_types::ServerName, Connector};
use std::{
    io::{self, Write},
    sync::Arc,
    time::Duration,
};

async fn get(host: String) -> io::Result<()> {
    let name = ServerName::try_from(host.clone())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let mut config = ritsu_tls::webpki_client_config().map_err(io::Error::other)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];

    let resolver = FileSystem::new(1, 1)?;
    let tcp = Stream::connect_host(&resolver, &*host, 443, Duration::from_secs(10)).await?;
    let mut tls = Connector::new(Arc::new(config)).connect(name, tcp).await?;
    eprintln!("Connected with {:?}", tls.protocol_version());

    let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    tls.write_all(request.as_bytes()).await?;
    tls.flush().await?;
    let mut buffer = vec![0; 16 * 1024];
    loop {
        // A missing close_notify is an error here. A real client would accept
        // it once the HTTP framing shows that the body is complete.
        let count = tls.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        io::stdout().write_all(&buffer[..count])?;
    }
    tls.shutdown().await
}

fn main() -> io::Result<()> {
    let Some(host) = std::env::args().nth(1) else {
        eprintln!("Usage: https_get HOST");
        std::process::exit(2);
    };
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(60), get(host)))
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}
