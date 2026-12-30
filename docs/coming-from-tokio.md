# Move a Tokio service to Ritsu

Start with one request handler. **Keep its task handle**: dropping it requests
cancellation instead of leaving the task running. If the handler needs only
Tokio or hyper I/O traits, [adapt the stream](#keep-a-library) before replacing
the protocol stack. See the [first hour](guide.md#first-hour) for setup.

## What replaces what?

Paths without a crate name start at `ritsu`.

| In your service | In Ritsu |
| --- | --- |
| `tokio::runtime::Builder` | `Runtime::builder().workers(n).build()`; drive the root with `block_on` |
| `tokio::spawn` | `runtime.spawn(f)` returns a `Result`. Use `runtime.spawner()` to pass spawning rights to handlers. |
| `spawn_blocking` | `blocking::spawn(closure)`; poll it to start submission |
| `tokio::select!` | `ritsu::select!`; put shutdown before a busy receive branch |
| `tokio::time::timeout` | `time::timeout(duration, f)` starts on first poll and checks `f` first |
| `sync::mpsc`, oneshot, watch, broadcast | `channel::bounded(n)` (`recv` returns a `Result`), `channel::oneshot`, `channel::watch`, `channel::broadcast` |
| Shared state | `sync::Mutex`, `sync::RwLock`, `sync::CancellationToken` |
| `tokio::net` | `io::TcpListener::bind(addr)` is synchronous; await `accept` or `io::TcpStream::connect` |
| `tokio::fs::read` | `fs::FileSystem::shared().read(path)` |
| Child processes and signals | `process::Command` and `signal::ctrl_c()` on Unix; enable `process` and `signal` respectively |
| `tokio_util::codec::Framed` | No general `Framed` equivalent. For delimited input use `io::BufReader::read_until(delimiter, dst, limit)` or keep the codec over an adapter. |
| hyper server and client | [ritsu-http](../crates/ritsu-http/README.md): `ritsu_http::serve` takes a shutdown token; use `ritsu_http::Client::request` for pooled requests |
| tokio-tungstenite | [ritsu-ws](../crates/ritsu-ws/README.md): `ritsu_ws::accept` or `ritsu_ws::connect` over a stream |
| tokio-rustls | [ritsu-tls](../crates/ritsu-tls/README.md): `ritsu_tls::Acceptor::accept` or `ritsu_tls::Connector::connect`; use `ritsu_tls::rustls` for configuration |

## Decide who stops the work

Borrow the handle when a timeout must be followed by cleanup. Passing it by
value instead drops the handle on timeout without waiting for cancellation.

```rust
use ritsu::{time::timeout, Runtime};
use std::{future::pending, time::Duration};

let runtime = Runtime::builder().workers(1).build().unwrap();
let mut task = runtime.spawn(pending::<()>()).unwrap();
runtime.block_on(async {
    assert!(timeout(Duration::from_millis(10), &mut task).await.is_err());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
});
runtime.shutdown();
```

- **Admission:** the builder defaults to 1,024 task slots per worker. `spawn`
  does not wait for space. Handle rejection or await `spawn_wait`.
- **Cancellation and panics:** a poll already running can still finish. Check
  `JoinError::is_panic()` for an unwinding task panic. Call `detach()` only
  when you can discard the result; runtime shutdown can still cancel the task.
- **Fairness:** `select!` polls top to bottom, even without `biased;`. An
  always-ready first branch can starve later ones. Losing futures are dropped
  before the handler runs; borrow a pinned future to preserve progress.
- **Blocking work:** once admitted, a closure runs even if you drop the wait.
  Await important jobs before exit. Runtime shutdown does not drain the shared
  blocking pool.
- **Shutdown:** stop accepting requests, then call `shutdown_graceful(grace,
  limit)` outside the workers. It closes admission, allows accepted tasks to
  finish for `grace`, then requests cancellation and waits up to `limit`.
  Check the result. Plain `shutdown()` skips the grace period.

## Keep a library

Enable the feature on [ritsu-compat](../crates/ritsu-compat/README.md) that
matches the library's trait bounds:

- `tokio-io`: pass `ritsu_compat::Compat::new(stream)` to a library expecting
  Tokio `AsyncRead` and `AsyncWrite`. For the reverse direction wrap a `Send +
  Unpin` Tokio stream in `ritsu_compat::FromTokio::new(stream)`.
- `hyper`: pass `Compat::new(stream)` for hyper `Read` and `Write`. Supply
  `HyperTimer` and `HyperExecutor::new(runtime.spawner())` where required.
  Monitor `rejected()` on the executor: a rejected future is dropped.

Both outbound adapters require `Unpin` and the corresponding Ritsu `PollRead`
or `PollWrite` trait. They do not start a Tokio runtime. If a dependency calls
`tokio::spawn` internally, keep that code in a Tokio runtime context.
