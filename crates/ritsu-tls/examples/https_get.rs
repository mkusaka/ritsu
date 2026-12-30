//! Fetch an https URL and print the response body.
//!
//! cargo run -p ritsu-tls --features http,webpki-roots --example https_get -- example.com
use ritsu::{fs::FileSystem, time::timeout, LocalExecutor};
use ritsu_http::{Client, ClientConfig, Error, TcpConnector};
use ritsu_tls::http::HttpsConnector;
use std::{
    io::{self, Write},
    sync::Arc,
    time::Duration,
};

async fn get(host: &str) -> Result<(), Error> {
    let resolver = Arc::new(FileSystem::new(1, 1)?);
    let config = if let Some(ca) = std::env::args_os().nth(2) {
        use ritsu_tls::rustls::{
            pki_types::{pem::PemObject, CertificateDer},
            RootCertStore,
        };
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_file(ca).map_err(Error::other)?)
            .map_err(Error::other)?;
        ritsu_tls::client_config(roots)
    } else {
        ritsu_tls::webpki_client_config()
    }
    .map_err(Error::other)?;
    let connector = HttpsConnector::new(TcpConnector::with_resolver(resolver), config);
    let client = Client::new(connector, ClientConfig::default());
    let mut response = client.get(&format!("https://{host}/")).await?;
    eprintln!("{:?}", response.head().status);
    let mut piece = vec![0; 16 * 1024];
    loop {
        let count = response.read(&mut piece).await?;
        if count == 0 {
            return Ok(());
        }
        io::stdout().write_all(&piece[..count])?;
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(host) = std::env::args().nth(1) else {
        eprintln!("Usage: https_get HOST[:PORT] [trusted-ca.pem]");
        std::process::exit(2);
    };
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(60), get(&host)))
        .map_err(|_| "timed out")??;
    Ok(())
}
