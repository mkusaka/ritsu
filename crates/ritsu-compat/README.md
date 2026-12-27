# ritsu-compat

Adapters between Ritsu and other async ecosystems. The core crate does not
depend on any of them. Each integration is a feature, and none is on by default.

| Feature | Ritsu stream to other traits | Other stream to Ritsu traits | Also provides |
| --- | --- | --- | --- |
| `futures-io` | `Compat<T>` implements `futures_io::AsyncRead` and `AsyncWrite` | `FromFutures<T>` | |
| `tokio-io` | `Compat<T>` implements `tokio::io::AsyncRead` and `AsyncWrite` | `FromTokio<T>` | |
| `hyper` | `Compat<T>` implements `hyper::rt::Read` and `Write` | | `HyperTimer`, `HyperExecutor` |

`Compat` accepts `ritsu::io::Stream`, `UnixStream`, their split halves and any
type that implements `ritsu::io::PollRead` or `PollWrite`.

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

## Behavior to know

- `Compat` never reads ahead. A cancelled call has transferred nothing, and
  `into_inner` loses no data.
- Close and shutdown send EOF without waiting for the peer. Flush does nothing
  on sockets.
- hyper offers uninitialized memory. This crate has no unsafe code, so it reads
  at most 8 KiB at a time into its own buffer and copies the bytes.
- `HyperExecutor` owns its tasks. Dropping the last clone cancels them. A task
  that holds a clone, such as an HTTP/2 connection, keeps the executor alive.
- hyper cannot observe a refused task. A full or closed runtime drops the
  future, which closes its connection. Check `HyperExecutor::rejected`.
- `flush` and `close_write` on `FromFutures` and `FromTokio` reach the inner
  writer. Flush explicitly when it buffers data.
- `tokio-io` uses Tokio's traits without a runtime. Tokio's own sockets still
  need a Tokio reactor. The hyper crate itself depends on Tokio's `sync` feature.

HTTP/2 of hyper works on the client and the server. The tests cover 50 streams at
once with bodies beyond the flow control window, a request that is given up, pings,
a graceful shutdown and a full runtime, all without TLS. hyper spawns a task for each
stream, so **bound them**: `max_concurrent_streams` of hyper limits a connection, and
the capacity of the runtime limits all. A refused stream ends with an error at its
client. TLS with ALPN, server push and other implementations as the peer are not
tested. ritsu-http itself speaks HTTP/1.1 only.

Workspace commands without `--all-features` skip
these tests. Run them with

```sh
cargo +stable test --locked -p ritsu-compat --all-features
```
