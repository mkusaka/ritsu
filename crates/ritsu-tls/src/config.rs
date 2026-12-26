//! Configurations with an explicit provider, so that they work whatever
//! rustls features other crates in the program enable.
use rustls::{
    client::WantsClientCert,
    crypto::CryptoProvider,
    pki_types::{CertificateDer, PrivateKeyDer},
    server::WebPkiClientVerifier,
    ClientConfig, ConfigBuilder, Error, RootCertStore, ServerConfig, WantsVerifier,
};
use std::sync::Arc;

/// The provider selected by the crate features. AWS-LC is used if both are
/// enabled.
pub fn crypto_provider() -> Arc<CryptoProvider> {
    #[cfg(feature = "aws-lc-rs")]
    return Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    // Deprecated for its lack of post-quantum key exchange. Selecting only
    // this feature accepts that.
    #[cfg(not(feature = "aws-lc-rs"))]
    #[allow(deprecated)]
    return Arc::new(rustls::crypto::ring::default_provider());
}

fn client() -> Result<ConfigBuilder<ClientConfig, WantsVerifier>, Error> {
    ClientConfig::builder_with_provider(crypto_provider()).with_safe_default_protocol_versions()
}

fn anonymous(builder: ConfigBuilder<ClientConfig, WantsClientCert>) -> ClientConfig {
    builder.with_no_client_auth()
}

/// Trust servers whose certificates chain to `roots`. No client certificate
/// is sent. Set `alpn_protocols` on the result to negotiate a protocol.
pub fn client_config(roots: RootCertStore) -> Result<ClientConfig, Error> {
    Ok(anonymous(client()?.with_root_certificates(roots)))
}

/// Like [`client_config`] with Mozilla's roots, compiled into the program.
/// They only change when the `webpki-roots` crate is updated.
#[cfg(feature = "webpki-roots")]
pub fn webpki_client_config() -> Result<ClientConfig, Error> {
    let roots = webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect();
    client_config(roots)
}

/// Like [`client_config`], but the operating system decides, including roots
/// added by its administrator. On macOS a verification may block the calling
/// thread while the system fetches revocation data.
#[cfg(feature = "platform-verifier")]
pub fn platform_client_config() -> Result<ClientConfig, Error> {
    use rustls_platform_verifier::BuilderVerifierExt;
    Ok(anonymous(client()?.with_platform_verifier()?))
}

/// Serve one certificate chain, starting with the server's own certificate.
/// No client certificate is requested.
pub fn server_config(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<ServerConfig, Error> {
    ServerConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)
}

/// Like [`client_config`], and present this certificate chain to servers that
/// request one. The chain starts with the client's own certificate.
pub fn client_config_with_identity(
    roots: RootCertStore,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<ClientConfig, Error> {
    client()?
        .with_root_certificates(roots)
        .with_client_auth_cert(chain, key)
}

/// Like [`server_config`], and require every client to present a certificate
/// that chains to `client_roots`. Authorization is up to the caller, from
/// [`TlsStream::peer_certificates`](crate::TlsStream::peer_certificates).
///
/// Revocation is not checked. Use [`WebPkiClientVerifier`] directly for
/// revocation lists or optional certificates.
pub fn server_config_with_client_auth(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    client_roots: RootCertStore,
) -> Result<ServerConfig, Error> {
    let provider = crypto_provider();
    let roots = Arc::new(client_roots);
    let verifier = WebPkiClientVerifier::builder_with_provider(roots, provider.clone())
        .build()
        .map_err(|e| Error::General(e.to_string()))?;
    ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(verifier)
        .with_single_cert(chain, key)
}
