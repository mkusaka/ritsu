# Serve HTTP/1.1 and HTTP/2 on one TLS listener

Use `ritsu-http` with `features = ["unstable-h2"]`, plus `ritsu` and
`ritsu-tls`. This API is experimental; pin the revision. Keep the direct
HTTP/1.1 API or [hyper through `ritsu-compat`](coming-from-tokio.md#keep-a-library)
for deployments that need the established path.

Pass a bound listener, a runtime spawner, a shutdown token and your PEM-loaded
certificate chain and private key. This example caps an echo route at 64 KiB
and spends a separate, listener-wide budget on HTTP protocol storage.

```rust
use std::{error::Error, sync::Arc, time::Duration};
use ritsu::{io::{TcpListener, TcpStream}, runtime::Spawner, sync::CancellationToken};
use ritsu_http::{proto::Status, requests::{serve_requests, Protocol, RequestExchange},
    Response, ServeConfig, ServeReport};
use ritsu_tls::{rustls::pki_types::{CertificateDer, PrivateKeyDer}, Acceptor, TlsStream};

async fn echo(mut request: RequestExchange<TlsStream<TcpStream>>) -> Result<(), ritsu_http::Error> {
    if request.request().path() != "/echo" {
        return request.respond(Response::new(Status::NOT_FOUND)).await;
    }
    let body = request.read_to_end(64 * 1024).await?;
    request.respond(Response::new(Status::OK).body(body)).await
}

async fn serve_tls(
    listener: TcpListener,
    spawner: Spawner,
    stop: CancellationToken,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<ServeReport, Box<dyn Error>> {
    let mut tls = ritsu_tls::server_config(chain, key)?;
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let acceptor = Acceptor::new(Arc::new(tls));
    let setup = move |tcp| {
        let acceptor = acceptor.clone();
        async move {
            let tls = acceptor.accept(tcp).await?;
            let protocol = Protocol::alpn(tls.alpn_protocol())?;
            Ok((tls, protocol))
        }
    };

    let mut config = ServeConfig::default();
    config.max_connections = 128;
    config.protocol_budget = 64 << 20;
    config.connection.limits.head_bytes = 16 << 10;
    config.connection.max_body_bytes = Some(64 << 10);
    config.setup_timeout = Duration::from_secs(5);
    config.connection.idle_timeout = Duration::from_secs(30);
    Ok(serve_requests(listener, spawner, config, stop, setup, echo).await?)
}

// Call this from your program; cancel `stop` from its signal handling.
fn run(stop: CancellationToken) -> Result<ServeReport, Box<dyn Error>> {
    use ritsu_tls::rustls::pki_types::pem::PemObject;
    let chain = CertificateDer::pem_file_iter("chain.pem")?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file("key.pem")?;
    let rt = ritsu::Runtime::new(4, 4096)?;
    let spawner = rt.spawner();
    rt.block_on(async {
        let listener = TcpListener::bind("0.0.0.0:8443".parse()?)?;
        serve_tls(listener, spawner, stop, chain, key).await
    })
}
```

- **Negotiate, don't guess.** Use the negotiated TLS ALPN, never the offered
  list. No ALPN selects HTTP/1.1 on this mixed endpoint. Bad TLS never falls
  back to plaintext. Cleartext prior knowledge is an explicit listener choice.
- **Budget the resources that matter.** Connection seats include handshakes and
  idle sockets. Size the runtime for those tasks and HTTP/2 stream handlers;
  the protocol budget excludes TLS, application heap and kernel buffers.
  The example's 64 MiB does not rule out that a few hostile connections
  [fill it with held streams](http2-api.md#held-streams-can-fill-the-servers-budget).
  The decoded H2 header policy does not replace the stricter wire/HPACK caps.
  The default upload and reply rate checks remain on; adjust them deliberately
  for interactive endpoints. Apply independent tenant or edge limits if one
  caller must not take every slot. See the [limits table](one-server.md#one-policy-wire-specific-enforcement).
- **Stream large bodies instead of raising the collector's cap.** Alternate
  `read` and `write` as needed, then explicitly `finish` a streamed response.
  A flush is local, not peer acknowledgement. Do not retry a cancelled write.
  A body read deadline reports `ritsu_http::Error::Timeout(ritsu_http::Phase::Body)`;
  the `?` in the echo handler propagates that error. Use
  `Phase::Application("dependency")` for an application deadline instead.
- **Handle shutdown explicitly.** Cancel `stop` on the first termination signal
  and drive the listener from outside its worker pool. Before calling the stop
  clean, inspect `aborted`, `running` and `running_handlers`; report remaining
  identities, not request data. A poll that never returns cannot be preempted.
  Detached application work and escaped WebSockets need their own owner.
