# Mini-Redis port trial

A non-published, standalone port of
[`tokio-rs/mini-redis` at `3d93b42bc363220f85af4fc9e1bebd35b588a4a3`](https://github.com/tokio-rs/mini-redis/tree/3d93b42bc363220f85af4fc9e1bebd35b588a4a3).
The [upstream MIT license](LICENSE) is unchanged. See the
[comparison and API findings](../../docs/mini-redis-port.md).

From the repository root on Unix, start the loopback server in one terminal
and use the CLI in another:

```sh
cargo +stable run --locked --manifest-path examples/mini-redis/Cargo.toml --bin mini-redis-server
cargo +stable run --locked --manifest-path examples/mini-redis/Cargo.toml --bin mini-redis-cli -- ping
```

Add `--features compat` before the binary's arguments to use Tokio's buffered
I/O through `ritsu-compat` and retain Tokio's channel and semaphore APIs.
The default uses Ritsu's own I/O and synchronization. Both use Ritsu tasks,
sockets, timers and signals. The native build retains `tokio-stream` for
stream composition only. The optional upstream telemetry exporter is not part
of this trial. Do not run this teaching server in production.

```sh
cargo +stable test --locked --manifest-path examples/mini-redis/Cargo.toml
cargo +stable test --locked --manifest-path examples/mini-redis/Cargo.toml --features compat
```
