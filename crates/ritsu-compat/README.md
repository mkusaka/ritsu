# ritsu-compat

Adapters between Ritsu and other async ecosystems. The core crate does not
depend on any of them. Each integration is a feature, and none is on by default.

| Feature | Ritsu stream to other traits | Other stream to Ritsu traits | Also provides |
| --- | --- | --- | --- |
| `futures-io` | `Compat<T>` implements `futures_io::AsyncRead` and `AsyncWrite` | `FromFutures<T>` | |
| `tokio-io` | `Compat<T>` implements `tokio::io::AsyncRead` and `AsyncWrite` | `FromTokio<T>` | |
| `hyper` | `Compat<T>` implements `hyper::rt::Read` and `Write` | | `HyperTimer`, `HyperExecutor` |

`Compat` accepts `ritsu::io::TcpStream`, `UnixStream`, their split halves,
`ritsu_tls::TlsStream` and any type that implements `ritsu::io::PollRead` or
`PollWrite`.

## Serve HTTP with hyper

Enable `hyper` on `ritsu-compat`, and `server` and `http1` on hyper 1.
This serves one connection with `http-body-util` 0.1.

```rust
use hyper::{service::service_fn, Response};
use ritsu::io::TcpListener;
use ritsu_compat::{Compat, HyperTimer};

async fn serve(listener: TcpListener) -> Result<(), Box<dyn std::error::Error>> {
    let (stream, _) = listener.accept().await?;
    let hello = service_fn(|_| async {
        Ok::<_, std::convert::Infallible>(Response::new(http_body_util::Full::new(
            hyper::body::Bytes::from_static(b"hello"),
        )))
    });
    hyper::server::conn::http1::Builder::new()
        .timer(HyperTimer)
        .serve_connection(Compat::new(stream), hello).await?;
    Ok(())
}
# let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
# let addr = listener.local_addr().unwrap();
# let client = async {
#     let mut tcp = ritsu::io::TcpStream::connect(addr).await.unwrap();
#     tcp.write_all(b"GET / HTTP/1.0\r\n\r\n").await.unwrap();
#     let mut buf = [0; 512];
#     let mut n = 0;
#     while !buf[..n].ends_with(b"hello") {
#         let read = tcp.read(&mut buf[n..]).await.unwrap();
#         assert!(read > 0);
#         n += read;
#     }
# };
# ritsu::LocalExecutor::new().run_until(ritsu::future::join(serve(listener), client)).0.unwrap();
```

The [loopback test](tests/hyper.rs) has complete client and server code.

## Limits for untrusted clients

This crate passes your hyper builder through and sets no limits. These are the defaults
of hyper 1.13 and what a public server has to add:

| Resource | Default of hyper | Set |
| --- | --- | --- |
| Time for a head, HTTP/1.1 | 30 s, also between requests, but **only with a timer** | `.timer(HyperTimer)` |
| Size of a head, HTTP/1.1 | About 400 KiB, 100 fields | `max_buf_size` |
| Size of a body | None | `http_body_util::Limited` |
| Time for a body, a handler or a slow reader | None | `ritsu::time::timeout` around each |
| Number of connections, time for a TLS handshake | None | A semaphore before `accept`, `ritsu::time::timeout` |
| Streams of an HTTP/2 connection | 200 | `max_concurrent_streams` |
| Fields of an HTTP/2 request | 16 KiB | `max_header_list_size` |
| Resets of an HTTP/2 connection | 20 waiting, 1024 for errors of the client | Keep them |
| Silent HTTP/2 connections | Stay open | `.timer(HyperTimer)` and `keep_alive_interval` |

Pings only find a peer that is gone. A client that answers them can still keep an HTTP/2
connection open without requests, so bound the lifetime of a connection too.

If you put a timer around each write instead, poll the timer before the write. A write
through `Compat` tries the socket on every poll, so at the deadline it can still take bytes
for a peer that reads nothing, and a timer that restarts on progress then runs again. Such a
timer never limits the total: add a minimum rate or a total limit. `ritsu::time::timeout`
around the whole send is a total limit.

## Behavior to know

- `Compat` never reads ahead. A pending single read or write has transferred
  nothing to or from the caller. `into_inner` loses no buffered data.
- Close, shutdown and flush forward to the stream. On sockets close and
  shutdown send EOF without waiting for the peer, and flush does nothing.
- hyper offers uninitialized memory. This crate has no unsafe code, so it reads into
  memory of the thread and copies the bytes. A read gets 8 KiB at first and up to
  256 KiB while reads are full. The thread clears that memory after each read and keeps
  at most 256 KiB. The connection keeps none.
- **An idle HTTP/1.1 connection keeps about 0.5 MB after a large download**, similar to
  Tokio. That is hyper's own read buffer, which grows with full reads. Ritsu cannot give it
  back. `max_buf_size` of hyper bounds it: with 64 KiB a connection with TLS kept 186 in
  place of 561 KB. It also bounds the size of a message head. HTTP/2 keeps about 0.1 MB.
- `HyperExecutor` owns its tasks. Dropping the last clone cancels them. A task
  that holds a clone, such as an HTTP/2 connection, keeps the executor alive.
- hyper cannot observe a refused task. A full or closed runtime drops the
  future, which closes its connection. Check `HyperExecutor::rejected`.
- `flush` and `close_write` on `FromFutures` and `FromTokio` reach the inner
  writer. Flush explicitly when it buffers data.
- `tokio-io` uses Tokio's traits without a runtime. Tokio's own sockets still
  need a Tokio reactor. In a Tokio task without budget `FromTokio` wakes the task
  itself, so that Ritsu does not take the pause for a silent peer.
- The HTTP client of Ritsu reuses a connection over these adapters only if it can see
  that no input is waiting: over `FromTokio` with, on Unix, a `tokio::net::TcpStream` or
  `UnixStream`, and everywhere a `tokio::io::DuplexStream`, also below TLS. Wrappers such
  as tokio-rustls, joined split halves, other streams, sockets on Windows and
  `FromFutures` get a new connection for each request.
  hyper's client has its own rules and is not affected.
- The hyper crate itself depends on Tokio's `sync` feature.

## HTTPS client with HTTP/2

The [client example](examples/https_client.rs) offers HTTP/2 and HTTP/1.1.
Run it from the source workspace. It trusts the system roots by default. For
[the local TLS example](https://github.com/mkusaka/ritsu/blob/main/crates/ritsu-tls/README.md#examples-and-tests),
use `https://localhost:8443/` and pass your own CA file as the second argument.

**Set `adaptive_window(true)` for large downloads.** With a round trip of 20 ms the defaults of
hyper reached 76 MiB/s and this setting 174. hyper may then hold up to 16 MiB for a consumer
that is slow. [All numbers and other settings](https://github.com/mkusaka/ritsu/blob/main/docs/receive.md#settings-over-a-distance)

```sh
cargo run -p ritsu-compat --features hyper --example https_client -- https://example.com/
```

- **ALPN:** put `h2` and `http/1.1` into `alpn_protocols` of the TLS configuration,
  then compare `TlsStream::alpn_protocol` with `h2`. Without offers a server speaks
  HTTP/1.1. If both sides have offers and none in common, the handshake fails.
- **Pool for one host:** a connection of HTTP/2 is a pool by itself. Clone its
  `SendRequest` for requests at the same time, and connect again once `ready` fails.
- **Pool for many hosts:** the legacy client of hyper-util works with `HyperExecutor`,
  `HyperTimer` and a small connector. [tests/pool.rs](tests/pool.rs) has all of it. Its
  `HttpConnector` and `TokioExecutor` need a Tokio runtime, so do not use those.
- **Second connection with HTTP/1.1:** if the sender is not ready, hyper-util waits in a
  separate task before returning the connection to its pool. A request just after a body
  can arrive first and open a second connection, with another handshake for TLS. This can
  happen on Tokio too. The pool can keep both connections.
  HTTP/2 shares one connection.
- **End of a connection:** graceful TLS shutdown sends `close_notify`. If the peer leaves
  without one, an unfinished HTTP/2 body can fail instead of reaching EOF.

## HTTP/2

The client and the server of hyper work, with and without TLS. hyper spawns a task
for each stream of a server, so **bound them**: `max_concurrent_streams` of hyper limits a
connection, and the capacity of the runtime limits all. A refused stream ends with an
error at its client. ritsu-http itself speaks HTTP/1.1 only.

| Tested | How |
| --- | --- |
| 50 streams at once with bodies beyond the flow control window, a request that is given up, a graceful shutdown | [with](tests/https2.rs) and [without TLS](tests/http2.rs) |
| Pings, a full runtime | without TLS |
| Selection by ALPN, a connection that is cut, an upload beside a download | with TLS |
| Bytes held for a slow consumer, and a download that is dropped | [with TLS](tests/download.rs) |
| curl with nghttp2 as the client, nginx as the server | [with TLS](tests/peers.rs) |
| Server push, trailers, proxies | not tested |

## What comes from Tokio

**No Tokio runtime runs.** No thread, reactor or timer of Tokio exists, and
[a test](tests/pool.rs) looks for its context and threads. hyper still brings some of
Tokio's crates, as libraries:

| Used | Tokio crates in the build | What they provide |
| --- | --- | --- |
| hyper with HTTP/1.1 | `tokio` with `sync` | Channels |
| hyper with HTTP/2 | also `io-util` of `tokio`, and `tokio-util` with `codec` and `io` | I/O traits and frames for the h2 crate |
| the legacy client of hyper-util | also `rt`, `net` and `time` of `tokio`, with `mio` | Compiled because its feature asks for them. Nothing starts them |

`scripts/dependencies.sh` checks the first row for this crate. For your own program use
`cargo tree -e normal -f '{p} {f}'`.

## Tests

Workspace commands without `--all-features` skip
these tests. Run them with

```sh
cargo +stable test --locked -p ritsu-compat --all-features
```
