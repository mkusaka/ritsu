//! Usage: https_server [address]
//!
//! Serves a greeting with a new certificate for localhost and writes the
//! authority that signed it to a new file in the temporary directory.
//! This example runs until killed. For graceful shutdown pass a clone of
//! `stop` to [the signal handler](https://github.com/mkusaka/ritsu/blob/main/crates/ritsu-http/examples/kv_server.rs)
//! before serving, with the `ritsu/signal` feature enabled.
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair};
use ritsu::{io::TcpListener, sync::CancellationToken, LocalExecutor, Runtime};
use ritsu_http::{proto::Status, serve_with, Exchange, Response, ServeConfig};
use ritsu_tls::{rustls::pki_types::PrivatePkcs8KeyDer, Acceptor};
use std::{net::SocketAddr, sync::Arc};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address: SocketAddr = std::env::args()
        .nth(1)
        .as_deref()
        .unwrap_or("127.0.0.1:8443")
        .parse()?;

    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(DnType::CommonName, "Ritsu example authority");
    let ca = CertifiedIssuer::self_signed(params, KeyPair::generate()?)?;
    let key = KeyPair::generate()?;
    let certificate = CertificateParams::new(["localhost".to_owned()])?.signed_by(&key, &ca)?;
    let key = PrivatePkcs8KeyDer::from(key.serialize_der());
    let mut config = ritsu_tls::server_config(vec![certificate.der().clone()], key.into())?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = Acceptor::new(Arc::new(config));

    let runtime = Runtime::new(4, 1024)?;
    let listener = TcpListener::bind(address)?;
    let roots = std::env::temp_dir().join(format!("ritsu-ca-{}.pem", std::process::id()));
    std::io::Write::write_all(&mut std::fs::File::create_new(&roots)?, ca.pem().as_bytes())?;
    let port = listener.local_addr()?.port();
    println!(
        "Listening on https://localhost:{port}/ with CA {}",
        roots.display()
    );

    // The handshake runs in the task of its connection, within setup_timeout.
    let setup = move |stream| {
        let acceptor = acceptor.clone();
        async move { acceptor.accept(stream).await }
    };
    let handler = |mut exchange: Exchange<_>| async move {
        let greeting = Response::text(Status::OK, "Hello over TLS\n");
        exchange.respond(greeting).await
    };
    let config = ServeConfig::default();
    let stop = CancellationToken::new();
    let serving = serve_with(listener, runtime.spawner(), config, stop, setup, handler);
    let result = LocalExecutor::new().run_until(serving);
    runtime.shutdown_timeout(std::time::Duration::from_secs(5))?;
    let report = result?;
    if !report.running.is_empty() {
        return Err(format!("{} connections did not drain", report.running.len()).into());
    }
    Ok(())
}
