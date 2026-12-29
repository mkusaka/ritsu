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

```rust,ignore
let executor = HyperExecutor::new(runtime.spawner());
loop {
    let (stream, _) = listener.accept().await?;
    let connection = hyper::server::conn::http1::Builder::new()
        .timer(HyperTimer)
        .serve_connection(Compat::new(stream), service_fn(handler));
    executor.execute(async move {
        if let Err(error) = connection.await {
            eprintln!("connection failed: {error}");
        }
    });
}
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

## Behavior to know

- `Compat` never reads ahead. A cancelled call has transferred nothing, and
  `into_inner` loses no data.
- Close and shutdown send EOF without waiting for the peer. Flush does nothing
  on sockets.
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
  need a Tokio reactor. The hyper crate itself depends on Tokio's `sync` feature.

## HTTPS client with HTTP/2

**Put a connection and the task that takes its bodies on one worker.** This is the better
start for a typical client that downloads:

```rust,ignore
let worker = 0;
let executor = HyperExecutor::on_worker(runtime.spawner(), worker);
let download = runtime.spawner().spawn_on(worker, fetch(uri, executor))?;
```

hyper reads in the task of the connection and hands each piece to your task. With
`HyperExecutor::new` they start on different workers, and pieces wake a thread. One
download over HTTP/2 with TLS against hyper on Tokio, lowest to highest of three hosts:

| | Throughput | CPU time per GiB |
| --- | ---: | ---: |
| `on_worker` | 0.90 to 1.00 | 0.91 to 0.99 |
| `new` | 0.69 to 0.86 | 1.42 to 1.92 |

- **When it hurts:** many large streams at once on one connection, or tasks that compute.
  All of them share that worker, whatever the others do. Use `new` there, and in a server.
  This follows from the design and is not measured.
- Give each connection the next worker if there are several.
- With HTTP/1.1 over TLS `new` reached 0.72 to 1.37 of Tokio's throughput, with 0.74 to 1.42
  of the CPU time.
- A task core whose spawns stay on their worker may make this unnecessary.

**Set `adaptive_window(true)` for large downloads.** With a round trip of 20 ms the defaults of
hyper reached 76 MiB/s and this setting 174. hyper may then hold up to 16 MiB for a consumer
that is slow. [All numbers and other settings](../../docs/receive.md#settings-over-a-distance)

[examples/https_client.rs](examples/https_client.rs) is a complete client to copy.
It trusts the roots of the platform and takes HTTP/2 or HTTP/1.1, as the server
prefers.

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
- **Second connection with HTTP/1.1:** hyper-util puts a connection back into its pool in a
  task of its own, not at the end of the body. A request that starts right after a body can
  come first and opens a second connection, with a TLS handshake. This happens on Tokio too,
  but more often with `HyperExecutor::new`. Both connections then stay in the pool, so it is
  one more handshake and not one for each request. HTTP/2 shares one connection.

  | 200 new clients, two requests in a row, second connections | Tokio | `new` | `on_worker` |
  | --- | ---: | ---: | ---: |
  | Bodies of 100 bytes | 0 | 11 | 0 |
  | 20 KB | 92 | 200 | 0 |
  | 100 KB | 0 | 200 | 200 |

  Measured without TLS on a loaded Mac. The numbers depend on timing.
- **End of a connection:** hyper ends it with `close_notify`. If the peer leaves without
  one, open streams fail and no body looks complete.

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
