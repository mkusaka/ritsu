# ritsu-tls

TLS clients and servers over Ritsu byte streams. [rustls](https://docs.rs/rustls)
does all protocol and cryptographic work. This crate contains no unsafe code.
Use the `ritsu_tls::rustls` re-export below so your configuration types match
those accepted by `Connector` and `Acceptor`.

```rust
use ritsu::io::{TcpListener, TcpStream};
use ritsu_tls::{rustls, Acceptor, Connector};
use std::{io, sync::Arc};

async fn ask(tcp: TcpStream, config: Arc<rustls::ClientConfig>) -> io::Result<Vec<u8>> {
    let name = "example.com".try_into().unwrap();
    let mut tls = Connector::new(config).connect(name, tcp).await?;
    tls.write_all(b"question").await?;
    tls.flush().await?;
    let mut answer = vec![0; 6];
    tls.read_exact(&mut answer).await?;
    tls.shutdown().await?;
    Ok(answer)
}

async fn answer(listener: TcpListener, config: Arc<rustls::ServerConfig>) -> io::Result<()> {
    let (tcp, _) = listener.accept().await?;
    let mut tls = Acceptor::new(config).accept(tcp).await?;
    let mut question = [0; 8];
    tls.read_exact(&mut question).await?;
    tls.write_all(b"answer").await?;
    tls.shutdown().await
}
```

Wrap handshakes in `ritsu::time::timeout`. A silent peer can delay them forever.
Run the handshake in the task of its connection, not in the accept loop.

## Configuration

`client_config` trusts the roots you pass. `webpki_client_config` and
`platform_client_config` use public roots. `server_config` serves one
certificate. For mutual authentication, use `client_config_with_identity` and
`server_config_with_client_auth`, then authorize by `TlsStream::peer_certificates`.
For anything else, use the builders of the re-exported `rustls`. No helper disables
verification.

Share one configuration between connections. It holds the session cache, so later
handshakes can resume. `TlsStream::handshake_kind` tells which ones did.
**Do not share `session_storage` or `ticketer` between server configurations with different
client authentication.** A client could resume in one a session that the other accepted.
Each configuration from a helper has its own store. If the host name selects the client
authentication, also compare the Host of each request with that name.

Set `alpn_protocols` on a configuration to negotiate a protocol, then read
`TlsStream::alpn_protocol`. `Accepting::read` returns the `ClientHello` first, so
a server can choose its configuration by SNI host name or ALPN offer. Early data
is not supported. A server configuration that enables it is refused.

| Feature | Default | Effect |
| --- | --- | --- |
| `aws-lc-rs` | yes | AWS-LC, with post-quantum key exchange. Used if both providers are enabled |
| `ring` | no | *ring*, without post-quantum key exchange |
| `tls12` | yes | TLS 1.2 besides 1.3 |
| `webpki-roots` | no | Mozilla's roots, compiled in |
| `platform-verifier` | no | Trust store and policy of the operating system |
| `http` | no | `http::HttpsConnector` for the `ritsu-http` client |

AWS-LC is the default because rustls uses it by default and has deprecated its
*ring* provider for the missing post-quantum support. On an Apple silicon Mac a
clean build of rustls took 42 seconds of CPU time with AWS-LC and 11 with *ring*.
Both need only a C compiler there. For *ring*, disable the default features and
enable `ring` and `tls12`. Without either provider, pass configurations with your
own `CryptoProvider`.

## Guarantees

- A write returns the number of bytes accepted by TLS. A dropped write accepted
  none, so repeating it cannot duplicate data.
- Encrypted records are sent by an operation stored in the stream. Dropping any
  future leaves it there, and the next call resumes it. Records are never torn,
  repeated or reordered. This holds even if the inner write suspends after
  unreported progress, except for `Unsplit`. It costs one allocation per batch.
- A dropped read loses no plaintext. The inner read must not consume bytes and
  then suspend. The streams in `ritsu::io` satisfy this.
- Reads yield after a bounded amount of record work. After the handshake,
  chargeable records without application data cost their size plus 64 bytes
  from a 256 KiB allowance. Exhaustion reports `InvalidData`; every 16 bytes
  of application data restore one byte, up to the initial allowance. rustls
  also enforces a separate limit on consecutive TLS 1.3 key updates.
- At most one batch of about 64 KiB is pending. The next write waits for it.
- The end of input is clean only after `close_notify`. Otherwise reads return
  `UnexpectedEof`, after all plaintext that arrived intact.

A write may return before its records are sent. The next write waits for
pending output; reads, flush and shutdown also drive that output. Call `flush` before waiting for something
else, and `shutdown` before dropping the stream. Otherwise the end of the last
write can be lost. A send that fails is reported by that write and by every later
one. Reads first return what has already arrived, then fail as well.

After `shutdown`, read until the end before dropping a TCP stream. Closing a socket
with unread input resets the connection, and TLS 1.3 session tickets count as input.
The peer can then lose the end of the data.

`shutdown` sends `close_notify`. `close_write` also closes the write direction of
the inner stream. `into_inner` returns the inner directions after TLS has ended.

## Full duplex

A read returns data even while records are blocked, and sends them meanwhile. Use
`split` to read and write concurrently in one task, or `into_split` for two tasks.
Two peers can then send large bodies at once if both keep reading. All the
guarantees above hold for the halves. Dropping the write half does not end the
direction. Call `shutdown` or `close_write` first.

This needs the two directions of the inner stream, which the `Transport` trait
provides. Ritsu's sockets, `TlsStream` itself and any pair of a reader and a writer
implement it. Wrap other streams in `Unsplit`. Its directions share the stream, so a
blocked write that yields to a read waits for the read to finish or a retry timer
of up to 64 ms. It drops pending writes, which must have written nothing, as
`AsyncWrite` requires.

## hyper and HTTP/2

`TlsStream` implements `PollRead` and `PollWrite`, so `ritsu_compat::Compat` gives it
to hyper. HTTP/2 needs `h2` in `alpn_protocols`. See the [README of
ritsu-compat](https://github.com/mkusaka/ritsu/blob/main/crates/ritsu-compat/README.md#https-client-with-http2).

## Known issue

With debug assertions, rustls 0.23.49 panics if a read after `shutdown` receives an
invalid record. It asserts that no alert follows `close_notify`. Release builds
return `InvalidData`.

## HTTPS

With the `http` feature, `HttpsConnector::new(TcpConnector::new(), config)` gives
`ritsu_http::Client` both schemes. It offers `http/1.1` by ALPN, sends and verifies
the host of the origin, and never pools the schemes together. The `connect_timeout`
of the client includes the handshake.

A server needs no feature. Call `Acceptor::accept` in the setup function of
`ritsu_http::serve_with`. The handshake then runs in the task of its connection and
is bounded by `setup_timeout`. A clean TLS shutdown sends `close_notify`;
an aborted connection may end without it.

## Examples and tests

From the source workspace, start [the server](examples/https_server.rs). In a
second terminal run [the client](examples/https_get.rs). Replace `CA.pem` with
the path printed by your server. Expect `Hello over TLS`.

```sh
cargo run -p ritsu-tls --example https_server
cargo run -p ritsu-tls --features http,webpki-roots --example https_get -- localhost:8443 CA.pem
```

The file replaces the public roots for this request. Trust only your own file.
Use `localhost`, not the IP address: the certificate must match the name. A new
server creates a new CA, so update the path after a restart. Delete the file
when done. Omit the path for a public server.

The tests use loopback sockets and in-memory streams. They check interoperability
with `openssl s_client` and `curl` if they are installed.
