# Move a Tokio service to Ritsu

Start with one request handler. **Keep its task handle**: dropping it requests
cancellation instead of leaving the task running. If the handler needs only
Tokio or hyper I/O traits, [adapt the stream](#keep-a-library) before replacing
the protocol stack. See the [first hour](guide.md#first-hour) for setup and
[feature candidates](feature-candidates.md) for API gaps not on the release path.

## What replaces what?

Paths without a crate name start at `ritsu`.

| In your service | In Ritsu |
| --- | --- |
| `tokio::runtime::Builder` | `Runtime::builder().workers(n).build()`; drive the root with `block_on` |
| `tokio::spawn` | `runtime.spawn(f)` returns a `Result`. Use `runtime.spawner()` to pass spawning rights to handlers. |
| `spawn_blocking` | `blocking::spawn(closure)`; poll it to start submission |
| `tokio::select!` | `ritsu::select!`; source order, as in Tokio's `biased;` |
| `tokio::time::timeout` | `time::timeout(duration, f)` starts on first poll and checks `f` first |
| `sync::mpsc`, oneshot, watch, broadcast | `channel::bounded(n)` (`recv` returns a `Result`), `channel::oneshot`, `channel::watch`, `channel::broadcast::channel(n)` (receivers get `Arc<T>`) |
| Shared state | `sync::Mutex`, `sync::RwLock`, `sync::CancellationToken` |
| `tokio::net` | `io::TcpListener::bind(addr)` is synchronous; await `accept` or `io::TcpStream::connect` |
| `tokio::fs::read` | `fs::FileSystem::shared().read(path)` |
| Child processes and signals | `process::Command` and `signal::ctrl_c()` on Unix; enable `process` and `signal` respectively |
| `tokio_util::codec::Framed` | No general `Framed` equivalent. For delimited input use `io::BufReader::read_until(delimiter, dst, limit)` or keep the codec over an adapter. |
| hyper server and client | [ritsu-http](../crates/ritsu-http/README.md): `ritsu_http::serve` takes a shutdown token; use `ritsu_http::Client::request` for pooled requests |
| tokio-tungstenite | [ritsu-ws](../crates/ritsu-ws/README.md): `ritsu_ws::accept` or `ritsu_ws::connect` over a stream |
| tokio-rustls | [ritsu-tls](../crates/ritsu-tls/README.md): `ritsu_tls::Acceptor::accept` or `ritsu_tls::Connector::connect`; use `ritsu_tls::rustls` for configuration |

## Updating an earlier Ritsu

These four changes are already on main. They do not require the moving core.

| Before | Now |
| --- | --- |
| `file.write_all(bytes).await?` with an owned `Vec<u8>` | `file.write_all_owned(bytes).await?` moves the same buffer without a copy. For a slice use `file.write_all(&buf[..n]).await?`, which copies for the cursor job. Positional writes and socket writes are unchanged. |
| `ritsu_http::Error::Timeout("metadata")` | `ritsu_http::Error::Timeout(ritsu_http::Phase::Application("metadata"))`. Use `Application` for your own labels even if they match a protocol phase. |
| `matches!(err, Error::Timeout("connect"))` | `matches!(err, Error::Timeout(Phase::Connect))`. `Timeout(_)` still works. When matching the non-exhaustive `Phase`, include a wildcard. |
| `cfg.write_timeout = limit` on `ritsu_http::ConnectionConfig` | `cfg.write_stall_timeout = limit`. The default did not change. Output that the stream takes resets the stall timer; response input does so only between calls that read the body. Keep the server's `write_timeout` and WebSocket's `send_timeout`. |
| `let key: verus_memory::Key = jobs.spawn(work())?;` | `let key: ritsu::runtime::JoinKey = jobs.spawn(work())?;`. Update annotations on spawn, join, and abort paths or let Rust infer the key. Do not substitute `future::Key`; the runtime key is opaque. |

The phase labels `connection limit`, `connect`, `connection setup`, `request head`,
`response head`, `body`, `write` and `stream cleanup` map respectively to
`ConnectionLimit`, `Connect`, `ConnectionSetup`, `RequestHead`, `ResponseHead`,
`Body`, `Write` and `StreamCleanup`. Their display strings are unchanged. A
handler timeout does not send a 504 by itself.

An accepted socket now counts toward `ServeConfig::max_connections` (default
1,024) until it is closed, also after a handler handed it on as a WebSocket or
another upgraded stream. A server that keeps more sockets than that open has to
raise the limit, and reports `Event::ConnectionLimit` when it is full.

## First programs

To move an HTTP service without preserving the Hyper stack, start with the
[compiled dual-version TLS listener](serve-both.md). It keeps one handler for
HTTP/1.1 and HTTP/2, with explicit connection, body and memory budgets. This
is an unstable native alternative, not a requirement for migration.

- **TCP chat:** call `subscribe()` for each peer; decide whether to disconnect a lagging reader. Race whole read and write loops, not a fresh `read_until` against each outgoing message.
- **HTTP JSON:** set `max_connections` on a mutable `ServeConfig` before `serve`. Its `setup_timeout` does not bound handlers. Label a handler deadline with `Error::Timeout(Phase::Application("lookup"))`. See the `ritsu_http` crate docs for a timed blocking lookup that sends a 504 response.
- **HTTPS:** enable `http` on **ritsu-tls**, not ritsu-http. See `ritsu_tls::http` for a bounded batch. Pool slots count connections, not unfinished application work.
- **WebSocket relay:** use `WebSocket::into_tcp_split` for TCP or `WebSocket::into_split` with an explicit splitter for other streams. Keep both peers' receivers running; see the `ritsu_ws` crate docs.

Tokio varies which `select!` branch it polls first unless you write `biased;`.
Ritsu always polls top to bottom. An always-ready or budget-hungry first branch
can starve later ones. Put shutdown before a busy accept loop. On Unix, enable
`signal` and pin `ctrl_c()` **once** so a signal cannot fall between accepts.

```rust
# #[cfg(all(unix, feature = "signal"))]
async fn accept_until_stop(listener: ritsu::io::TcpListener, mut start: impl FnMut(ritsu::io::TcpStream))
    -> std::io::Result<()>
{
    let mut stop = std::pin::pin!(ritsu::signal::ctrl_c());
    loop {
        ritsu::select! {
            result = &mut stop => return result,
            conn = listener.accept() => start(conn?.0),
        }
    }
}
```

When two data branches both need service, keep the stop branch first and give
first poll to the branch that *didn't* win last time. Mini-Redis uses one command
or one publication per turn; switching the order does not interrupt a write
that is already in progress. The inputs must be safe to drop and retry.

```rust
use ritsu::{future::race, LocalExecutor};
use std::future::{pending, ready};

LocalExecutor::new().run_until(async {
    let mut prefer_message = false;
    for expected in ["command", "message"] {
        let command = ready("command");
        let message = ready("message");
        let winner = ritsu::select! {
            _ = pending::<()>() => break, // Substitute your shutdown future.
            result = async {
                if prefer_message { race(message, command).await }
                else { race(command, message).await }
            } => result,
        };
        assert_eq!(winner, expected);
        prefer_message = winner == "command";
    }
});
```

For a **file copy**, `File::write_all` borrows a slice and copies the chunk for
the file job; `File::write_all_owned` moves a vector instead. `Transfer` still
tracks progress across completed writes, and can resume after cancellation on
sinks like TCP where a dropped write has no effect. For a file, check
cancellation between chunks: dropping an in-flight write does not undo it.
Report only complete chunks. The destination retains a prefix on cancellation;
this is not an atomic replacement or a guarantee of durability.

```rust
use ritsu::{fs::File, io::AsyncRead, sync::CancellationToken};

async fn copy(src: &mut File<'_>, dst: &File<'_>, stop: &CancellationToken)
    -> std::io::Result<()>
{
    let mut buf = [0; 16384];
    let mut copied = 0u64;
    while !stop.is_cancelled() {
        let n = src.read(&mut buf).await?;
        if n == 0 { return Ok(()); }
        dst.write_all(&buf[..n]).await?;
        copied += n as u64;
        println!("{copied} bytes copied");
    }
    Err(std::io::ErrorKind::Interrupted.into())
}
```

## Addresses, time and channels

**TCP:** bind a local `SocketAddr` synchronously; connect to a known address
asynchronously. Use `connect_host` when you have a host and port: resolution
uses the supplied `FileSystem`, and connection attempts race with a per-attempt
limit. Put `time::timeout` around the whole call for a total deadline. There is
no ambient `ToSocketAddrs` conversion on `bind` or numeric `connect`.

```rust
use ritsu::{fs::FileSystem, io::{TcpListener, TcpStream}, LocalExecutor};
use std::time::Duration;

LocalExecutor::new().run_until(async {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into())?;
    let addr = listener.local_addr()?;
    let _numeric = TcpStream::connect(addr).await?;
    let _named = TcpStream::connect_host(FileSystem::shared(), "localhost",
                                         addr.port(), Duration::from_secs(1)).await?;
    std::io::Result::Ok(())
}).unwrap();
```

**Worker clocks:** unlike Tokio's `time::pause()`, Ritsu's `test-clock` scope
is per future, not a property of the runtime. Wrap every spawned task that
reads the virtual clock. Use `time::now()` with `Timer::at` and keep the test
watchdog outside the scope on real time. `#[ritsu::test]` alone uses a local
executor, not a worker runtime.

```rust
# #[cfg(feature = "test-clock")]
# {
use ritsu::{time::{self, TestClock, Timer}, Runtime};
use std::time::Duration;

let runtime = Runtime::new(1, 4).unwrap();
let clock = TestClock::new();
let second = Duration::from_secs(1);
let due = clock.now() + second;
let task = runtime.spawn(clock.scope(async move {
    Timer::at(due).await;
    time::now()
})).unwrap();
clock.advance(second);
let fired = runtime.block_on(time::timeout(second, task)).unwrap().unwrap();
assert_eq!(fired, due);
# }
```

**Channels:** MPSC's Tokio `None` becomes `Err(RecvError)` once the queue is
empty and the senders are gone. Await a oneshot directly. Broadcast receivers
get `Arc<T>` and return `Lagged(n)` before resuming at the oldest retained item;
`Closed` means none remain. Decide whether to resume or disconnect a lagging
peer. For concurrency limits, `Semaphore::acquire()` already returns an owned
permit; no outer `Arc` or `acquire_owned()` is necessary.

```rust
use ritsu::{channel::{broadcast, mpsc, RecvError}, LocalExecutor};
use broadcast::RecvError::{Closed, Lagged};

LocalExecutor::new().run_until(async {
    let (tx, mut rx) = mpsc::bounded::<u8>(1);
    drop(tx);
    assert_eq!(rx.recv().await, Err(RecvError));

    let (tx, mut rx) = broadcast::channel(1);
    tx.send(1).unwrap();
    tx.send(2).unwrap();
    drop(tx);
    assert_eq!(rx.recv().await, Err(Lagged(1)));
    assert_eq!(*rx.recv().await.unwrap(), 2);
    assert_eq!(rx.recv().await, Err(Closed));
});
```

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
  does not wait for space. Handle rejection or await `spawn_wait`. When you
  only need to report why a future was rejected, use `spawn(f).map_err(|e| e.kind())?`.
  Keep the full error if you need `into_inner()` for retry.
- **Cancellation and panics:** a poll already running can still finish. Check
  `JoinError::is_panic()` for an unwinding task panic. Call `detach()` only
  when you can discard the result; runtime shutdown can still cancel the task.
- **Blocking work:** once admitted, a closure runs even if you drop the wait.
  Await important jobs before exit. Runtime shutdown does not drain the shared
  blocking pool.
There are three different shutdown steps:

1. **Stop accepting peers:** break the accept loop and drop the listener;
   opened sockets stay open.
2. **Notify and drain application work:** signal handlers with a
   `CancellationToken` (or close a shutdown channel), then join them or wait
   for their `WaitGroup` guards. This lets handlers finish at safe boundaries.
3. **Stop the runtime** from outside its workers: `shutdown_graceful(grace,
   limit)` closes task admission, allows accepted tasks to finish for up to
   `grace`, then requests cancellation and waits up to `limit` for worker exit,
   subject to the [documented exceptions](../crates/ritsu/src/runtime/shutdown.rs).
   Plain `shutdown()` skips grace and has no deadline.

```rust
use ritsu::{io::TcpListener, sync::CancellationToken, Runtime};
use std::time::Duration;

let runtime = Runtime::new(1, 4).unwrap();
let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
let stop = CancellationToken::new();
let peer = stop.clone();
let handler = runtime.spawn(async move { peer.cancelled().await }).unwrap();
// The accept loop has returned.
drop(listener);
stop.cancel();
runtime.block_on(handler).unwrap();
let limit = Duration::from_secs(1);
runtime.shutdown_graceful(limit, limit).unwrap();
```

## Keep a library

Enable the feature on [ritsu-compat](../crates/ritsu-compat/README.md) that
matches the library's trait bounds:

- `tokio-io`: pass `ritsu_compat::Compat::new(stream)` to a library expecting
  Tokio `AsyncRead` and `AsyncWrite`. Keep existing buffering with
  `tokio::io::BufWriter::new(Compat::new(stream))`, and flush at protocol
  boundaries. For the reverse direction wrap a `Send +
  Unpin + 'static` Tokio stream in `ritsu_compat::FromTokio::new(stream)`. The HTTP
  client of Ritsu reuses connections only over [some of these streams](../crates/ritsu-compat/README.md#behavior-to-know).
- `hyper`: pass `Compat::new(stream)` for hyper `Read` and `Write`. Supply
  `HyperTimer` and `HyperExecutor::new(runtime.spawner())` where required.
  Monitor `rejected()` on the executor: a rejected future is dropped.

Both outbound adapters require `Unpin` and the corresponding Ritsu `PollRead`
or `PollWrite` trait. They do not start a Tokio runtime. If a dependency calls
`tokio::spawn` internally, keep that code in a Tokio runtime context. For a
synchronous client that only drives its own futures, use a `LocalExecutor` and
`run_until`; keep that executor on its owning thread. Use a `Runtime` if the
client also submits worker tasks.
