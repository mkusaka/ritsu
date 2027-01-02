# Coming from Tokio

Moving an existing service? See the [migration table](coming-from-tokio.md) for HTTP, WebSocket, TLS and trait adapters.

This page shows how to write a program with Ritsu if you know Tokio. Ritsu is
experimental and unpublished. Read [current limits](#current-limits) before
choosing it. The API documentation, built with `cargo doc -p ritsu --open`,
describes cancellation for individual operations.

**The main difference: dropping the handle of a task cancels the task.** In Tokio the
task runs on. In Ritsu, call `detach` for that. See
[below](#dropping-a-handle-cancels-the-task).

## First hour

Use stable Rust in the source workspace. Until publication, keep the crates together.
In a separate project, run `cargo add --path ../ritsu/crates/ritsu` if the checkout
is next to your project. Add the protocol crates you need the same way.

1. [Start two workers, spawn a task, time out and cancel it](../crates/ritsu/README.md).
   Borrow the handle to wait for cancellation. Pass it by value to cancel on timeout
   without waiting. [Shut down](#shutting-down) from outside the workers.
2. Run `cargo run -p ritsu --example roundtrip`. A client sends one byte. The
   [server](../crates/ritsu/examples/roundtrip.rs) echoes it and both tasks exit.
3. Run `cargo run -p ritsu-http --example hello_server -- 127.0.0.1:8080 30`.
   In another terminal run `cargo run -p ritsu-http --example http_load -- 4 1 127.0.0.1:8080`.
   The server stops accepting after 30 seconds and prints its [drain report](../crates/ritsu-http/README.md#listening).
   For your own request, call [get](../crates/ritsu-http/README.md#bounded-get) with
   `http://127.0.0.1:8080/`. It limits the body to 4096 bytes and both attempts together to 1.5 seconds.
4. [Use a local certificate](../crates/ritsu-tls/README.md#examples-and-tests), then
   [echo a WebSocket message](../crates/ritsu-ws/README.md#examples). If a bind fails
   with `AddrInUse`, choose a free port and change it at both ends.

### Tasks

| Task | Tokio | Ritsu |
| --- | --- | --- |
| Run one future | `Runtime::block_on(f)` | `LocalExecutor::new().run_until(f)`, or `Runtime::block_on(f)` |
| Main function | `#[tokio::main]` | `#[ritsu::main]` or `#[ritsu::main(workers = 4)]`, with the `macros` feature |
| Start a task | `tokio::spawn(f)` | `runtime.spawn(f)?`, or `Spawner::current()?.spawn(f)?` in a task. It fails when the runtime is full |
| Let it run without a handle | `drop(handle)` | `handle.detach()` |
| Cancel it | `handle.abort()` | `drop(handle)` or `handle.abort()` |
| Tasks that are not `Send` | `LocalSet`, `spawn_local` | `LocalExecutor::spawn_local` |
| Many tasks | `JoinSet` | `runtime.join_set()`, or `runtime.group()` for results in order |
| Blocking call | `spawn_blocking(c)`, starts at once | `blocking::spawn(c)`, starts when polled |

### Waiting

| Task | Tokio | Ritsu |
| --- | --- | --- |
| First of several | `select!`, random order | `select!`, from top to bottom. `future::race` for two |
| All of them | `join!`, `try_join!` | `join!`, `future::try_join`, `future::try_join_all` |
| Delay | `time::sleep(d)`, counts from the call | `time::sleep(d)`, counts from the first poll |
| Time limit | `time::timeout(d, f)` | `time::timeout(d, f)`, counts from the first poll |
| Regular work | `time::interval(d)` | `time::Interval::new(d)?` |
| Ask tasks to stop | `CancellationToken` of tokio-util | `sync::CancellationToken`, without child tokens |

### Channels and locks

| Task | Tokio | Ritsu |
| --- | --- | --- |
| Queue | `mpsc::channel(n)`. `recv` gives an `Option` | `channel::mpsc::bounded(n)`. `recv` gives a `Result` |
| Queue with several receivers | None | `channel::bounded(n)` |
| One value | `oneshot::channel()` | `oneshot::channel()` |
| Bounded history | `broadcast`, clones the value | `channel::broadcast`, gives an `Arc` and reports lag |
| Latest value | `watch`, `changed` then `borrow` | `channel::watch`, `changed` returns an `Arc` of the value |
| Lock across an await | `sync::Mutex`, `RwLock` | `sync::Mutex`, `RwLock` |
| Limit concurrency | `Semaphore`, with `acquire_many` and `close` | `sync::Semaphore`, one permit per call, cannot be closed |
| Wake one task | `Notify::notify_one` | `sync::Notify::notify_one` |
| Wake all tasks | `Notify::notify_waiters` | `sync::Event::notify_all` |

### Input and output

| Task | Tokio | Ritsu |
| --- | --- | --- |
| Listen | `TcpListener::bind(a).await?` | `io::TcpListener::bind(a)?`, takes a `SocketAddr` |
| Connect | `TcpStream::connect("host:80")` | `io::TcpStream::connect(address)`, or `TcpStream::connect_host` for a name |
| UDP | `UdpSocket` | `io::UdpSocket` |
| Read and write at once | `split`, `into_split` | `split`, `into_split` |
| Read lines | `BufReader::lines` | `io::BufReader::read_until`, with a limit |
| Any stream | `AsyncRead`, polls | `io::AsyncRead`, async methods. [ritsu-compat](../crates/ritsu-compat/README.md) converts |
| Files | `tokio::fs::read(p)` | `fs::FileSystem::shared().read(p)` |
| Child process on Unix | `process::Command` | `process::Command`, with the `process` feature |
| Ctrl-C on Unix | `signal::ctrl_c()` | `signal::ctrl_c()`, with the `signal` feature |

## Run a future and spawn tasks

There is no global runtime. A `LocalExecutor` runs one future on the current
thread. A `Runtime` owns worker threads for `Send` tasks, which may resume on
another worker after a suspension. Use `spawn_local` for thread-affine work.

```rust
use ritsu::{LocalExecutor, Runtime};

fn main() -> std::io::Result<()> {
    // Two workers sharing 128 places for unfinished tasks.
    let runtime = Runtime::new(2, 64)?;
    let spawner = runtime.spawner();

    let answer = LocalExecutor::new().run_until(async move {
        let parent = spawner.clone();
        let task = spawner
            .spawn(async move {
                // Spawner::current() would also find this runtime.
                let child = parent.spawn(async { 40 }).unwrap();
                child.await.unwrap() + 2
            })
            .unwrap();
        task.await.unwrap()
    });
    assert_eq!(answer, 42);

    runtime.shutdown();
    Ok(())
}
```

- **Spawning can fail.** Each worker has a fixed capacity, and `spawn` does not
  wait for room. The error returns your future. `spawn_wait` waits instead.
- Awaiting a handle returns a `Result`. As in Tokio, a `JoinError` distinguishes a
  panic from cancellation. Unlike in Tokio, dropping the handle cancels the task.
  `Spawner::shield` lets an admitted step continue if its caller leaves. It
  does not protect a step still waiting for admission or prevent shutdown.
  Both `shield` and `spawn_wait` need a free slot for the child. See the
  [capacity and nested work](runtime.md#waiting-for-capacity).
- Shutting down or dropping the runtime cancels outstanding tasks and joins the
  workers. It blocks the thread, and a task that never yields blocks it forever.
  See [Shutting down](#shutting-down) for the bounded forms.

## Dropping a handle cancels the task

This is the main difference from Tokio, where a dropped `JoinHandle` detaches the
task. In Ritsu, `runtime.spawn(work())` with an ignored handle requests
cancellation at once. A poll that is already running can still finish.

- Keep the handle, or put the task in a `join_set()` or `group()`. Dropping either
  collection cancels its tasks. Name a `JoinSet` child key with
  `ritsu::runtime::JoinKey`. It belongs to the set that issued it, and joining
  the child retires it.
- Call `detach` to let the task continue without a handle. Shutdown still cancels
  it. A task from `LocalExecutor::spawn_local` can detach too, but it only runs
  while the executor is being driven.
- To ask a task to clean up, share a `sync::CancellationToken` and keep awaiting
  the handle.

```rust
use ritsu::{future, sync::CancellationToken, LocalExecutor, Runtime};

let runtime = Runtime::new(1, 8).unwrap();
let stop = CancellationToken::new();
let signal = stop.clone();
let task = runtime
    .spawn(async move {
        let work = std::future::pending::<()>();
        future::race(work, signal.cancelled()).await;
        "cleaned up"
    })
    .unwrap();

stop.cancel();
assert_eq!(LocalExecutor::new().run_until(task).unwrap(), "cleaned up");
runtime.shutdown();
```

`future::race` drops the losing future. Its side effects remain.

## Shutting down

```rust
use ritsu::Runtime;
use std::time::Duration;

let runtime = Runtime::new(2, 64).unwrap();
runtime.spawn(async { /* work */ }).unwrap().detach();
// Finish accepted tasks for up to 10 s, then cancel and wait for up to 1 s.
let result = runtime.shutdown_graceful(Duration::from_secs(10), Duration::from_secs(1));
if let Err(error) = result {
    for worker in error.workers() {
        eprintln!("worker {} is blocked", worker.index());
    }
}
```

- `shutdown_timeout(limit)` requests cancellation at once and reports workers
  still blocked at the deadline. This is not a hard bound on return time:
  joining a worker can still wait for thread-local destructors. See
  [`Runtime::shutdown_timeout`](../crates/ritsu/src/runtime/shutdown.rs) for exceptions.
- `shutdown_background()` does not wait. Use it to drop a runtime inside a task.
- During a graceful shutdown, running tasks cannot spawn others. The submission
  fails and returns the future.
- A blocked worker keeps its tasks. Their handles stay pending until the blocking
  call returns. See [the details](runtime.md#shutdown-with-a-deadline).

## Blocking work

A blocking call stalls every task on its worker. Hand it to the shared pool and
await the result.

```rust
use ritsu::{blocking, LocalExecutor};

let total = LocalExecutor::new()
    .run_until(blocking::spawn(|| (1..=1000u64).sum::<u64>()))
    .unwrap();
assert_eq!(total, 500500);
```

- The pool needs no setup and defaults to a limit of 512 threads. When its queue is full, the
  call waits.
- Unlike Tokio's `spawn_blocking`, nothing starts until you await or poll the
  future. Dropping it after admission does not stop the closure.
- Neither process exit nor `Runtime::shutdown_graceful` waits for the shared
  pool. Wait for important jobs before shutdown. See [the details](runtime.md#shared-blocking-pool).

There is no `block_in_place`, because a started task cannot leave its worker. Move
the data into the closure and return it. The
[reasons and alternatives](runtime.md#why-there-is-no-block_in_place) are listed
separately.

To limit a class of work, or to finish it before exit, create a `Pool`.

```rust
use ritsu::{blocking::Pool, LocalExecutor};

let pool = Pool::new(4, 64).unwrap();
let answer = LocalExecutor::new().run_until(async {
    let result = pool.submit_wait(|| 42).await.unwrap();
    result.await.unwrap()
});
assert_eq!(answer, 42);
pool.shutdown();
```

`submit_wait` waits for a place in the queue. `submit` fails when it is full and
returns the closure in the error. The job runs to completion even if you drop the
receiver.

Long computations also need to yield. Cooperative operations share a budget
of 64 units per Ritsu poll. When it runs out, the next checkpoint yields so a
surrounding timeout can fire. Code that
only computes, or only uses `try_` calls, should call `coop::checkpoint().await` in
its loop.

## Channels and locks

```rust
use ritsu::{channel::mpsc, LocalExecutor, Runtime};

let runtime = Runtime::new(2, 8).unwrap();
let (tx, mut rx) = mpsc::bounded(16);
let mut producers = runtime.group();
for id in 0..3 {
    let tx = tx.clone();
    producers
        .spawn(async move { tx.send(id).await.unwrap() })
        .unwrap();
}
drop(tx);

let sum = LocalExecutor::new().run_until(async {
    let mut sum = 0;
    while let Ok(value) = rx.recv().await {
        sum += value;
    }
    for result in producers.join_all().await {
        result.unwrap();
    }
    sum
});
assert_eq!(sum, 3);
runtime.shutdown();
```

- `recv` returns a `Result`, not an `Option`. It fails once the channel is closed
  and drained.
- `spsc`, `priority`, `broadcast`, `watch`, `rendezvous` and `oneshot` are
  available as well.
- A new sender may take only space not reserved for overdue retries. There is no
  public `reserve` method. See the [retry rules](fair-queue.md#who-can-take-a-unit).
- Dropping a pending queue `recv` consumes nothing. Dropping a pending `send`
  drops its unsent value. A rendezvous receiver may already have taken it.
- `sync::Mutex`, `RwLock` and `Semaphore` serve waiters in FIFO order. The mutex
  boxes its value. `lock_owned`,
  `read_owned` and `write_owned` return guards that can move into a spawned task.
- Do not await a second `RwLock` read while holding a read guard. A writer queued in
  between deadlocks both.

## Timeouts

```rust
use ritsu::{time::{sleep, timeout}, LocalExecutor};
use std::time::Duration;

let result = LocalExecutor::new().run_until(timeout(
    Duration::from_millis(5),
    sleep(Duration::from_secs(60)),
));
assert!(result.is_err());
```

A timeout drops the future it wraps. It cannot interrupt a running poll, and it
does not undo a partial write or stop a blocking job. If the operation and the
timer are both ready, the operation wins.

Timers and sockets work with either executor and need no setup.

## Files

`fs::FileSystem` uses separate shared pools for file operations and name
resolution. A private instance runs both on its own threads.

```rust
use ritsu::{fs::FileSystem, LocalExecutor};

fn main() -> std::io::Result<()> {
    let fs = FileSystem::shared();
    let path = std::env::temp_dir().join(format!("ritsu-guide-{}", std::process::id()));

    LocalExecutor::new().run_until(async {
        let file = fs.create(&path).await?;
        file.write_all(b"hello").await?;
        file.sync_all().await?;
        file.close().await?;
        assert_eq!(fs.read(&path).await?, b"hello");
        fs.remove_file(&path).await
    })
}
```

- `FileSystem::new(threads, capacity)` creates a private service, which can be
  drained and shut down.
- Operations wait when the queue is full. The capacity bounds queued work, not the
  number of callers.
- `write_all(&[u8])` copies into the file job; `write_all_owned(Vec<u8>)`
  transfers the vector without copying. A cancelled write may still happen;
  inspect the file before retrying. An admitted `read_owned` or
  `read_vectored` can advance the cursor and lose the data. `AsyncRead::read`
  seeks back on cancellation, which cannot recover bytes on a pipe.
- `File` borrows the `FileSystem`. A spawned task can own a file opened through
  `shared`. With a private service, own an `Arc<FileSystem>` and open the file in
  the task.
- For positional reads and writes that return your buffer, see
  [owned file operations](files.md). Linux can run them on
  [io_uring](uring.md) with the `uring` feature.

## Networking

For a TLS service, see the [compiled HTTP/1.1 and HTTP/2 listener](serve-both.md),
including ALPN, a memory budget and the shutdown report.

The [counter example](../crates/ritsu/examples/counter.rs) is a
small server with a bounded queue. [I/O and cancellation](io.md) describes
partial transfers, UDP and Unix sockets.

For HTTPS, use [`serve_with` and `Acceptor`](../crates/ritsu-tls/README.md#https)
with a [shutdown token](../crates/ritsu-http/README.md#listening). Only the client
needs `ritsu-tls/http` for `HttpsConnector`. Bound the [whole GET](../crates/ritsu-http/README.md#bounded-get), including the body and retries.
HTTP protocol deadlines report `ritsu_http::Error::Timeout(Phase)`; label
handler deadlines with `ritsu_http::Phase::Application("dependency")`.

[ritsu-ws](../crates/ritsu-ws/README.md) adds WebSocket. With its `http` feature,
`ritsu_ws::http::accept` turns a request handled by
[ritsu-http](../crates/ritsu-http/README.md) into a connection. `recv` can be
dropped in a `select!` without losing a message. For chat, a `channel::bounded`
per peer limits queued messages, not bytes. Keep receiving while a [split sender](../crates/ritsu-ws/README.md#behind-an-http-server)
waits for a slow reader.

## Current limits

- No release or stable API yet.
- Linux and macOS have native readiness drivers. Runtime workers wait for their
  own sockets there. A worker in a long computation notices its sockets only
  between polls, so move blocking work to `blocking::spawn`. Other platforms use a fallback
  based on `async-io`.
- [Adapters](coming-from-tokio.md#keep-a-library) support Tokio I/O traits, but
  code that starts Tokio tasks still needs a Tokio runtime.
- Use [diagnostics](diagnostics.md) counters for runtime metrics. See [feature candidates](feature-candidates.md) for proposed additions.
- The proofs cover parts of the implementation. See
  [trusted boundaries](tcb.md) before relying on them.
