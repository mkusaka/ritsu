# Demo service

[ritsu-demo](../crates/ritsu-demo) stores pastes and runs a chat room. It uses
only public APIs of ritsu, ritsu-http, ritsu-tls and ritsu-ws, to find out what
is missing when they are used together. The [friction log](#friction-log) is the
result.

```sh
cargo +stable run --release --locked -p ritsu-demo --features service
curl -T Cargo.toml http://127.0.0.1:8080/pastes/manifest
curl http://127.0.0.1:8080/pastes/manifest
curl http://127.0.0.1:8080/metrics
```

`ritsu-demo --help` lists the options. The `service` feature keeps the optional
features of ritsu out of the tests of other crates, since Cargo unifies features
in workspace builds.

## Behavior

| Topic | Choice |
| --- | --- |
| Upload | Streamed to a temporary file, synced, renamed under the index lock, then the directory is synced. Only then is it acknowledged |
| Download | Opened under a read lock, so ETag, length and content belong together. A later replacement does not affect it |
| Names | 1 to 64 letters, digits, `-` and `_`. Nothing is decoded, so nothing can leave the directory |
| Sizes | Announced lengths are refused before the body is read, chunked bodies while they arrive. Paste, store and paste count are limited |
| Browsers | Unknown Host or a foreign Origin gets 421. This covers DNS rebinding and forged requests |
| Network | Loopback by default. Another address needs `--allow-host`. There is no authentication |
| Chat | Numbered lines from a broadcast channel with 256 messages of history. A gap is announced. The fourth gap, or 10 s without taking a byte, ends the connection |
| Limits | One token bucket per address for requests and another for chat messages. IPv6 clients share one per /64 |
| Command | `--hook` runs once per stored paste, without a shell, with an empty environment except PATH, PASTE_NAME and PASTE_SIZE. SIGKILL after the timeout. A full queue delays uploads |
| Cleanup | A supervised task deletes files of abandoned uploads and expired pastes |
| Log | JSON lines on stderr. A task local adds the request id, also to the command it caused. A full queue drops lines and counts them |

The first SIGTERM or SIGINT starts the shutdown. `--drain-ms` bounds it. Requests
get 70 percent, commands may use up to 90 and the workers the rest. The exit code
is 0 if everything finished, 3 if something was cut off and 130 after a second
signal.

An operation that was acknowledged survives a restart. One that was cut off may
or may not have taken effect. A command can be lost in a crash, because its queue
is in memory.

## Tests

```sh
cargo +stable test -p ritsu-demo --features service
RITSU_DEMO_SECONDS=300 cargo +stable test --release -p ritsu-demo --features service --test load -- --nocapture
```

The [service tests](../crates/ritsu-demo/tests/service.rs) start the binary for
each feature. The [load test](../crates/ritsu-demo/tests/load.rs) runs once per I/O
driver.

1. Paste clients upload, replace, read and delete over HTTP and HTTPS. A body
   names its own seed and length, so truncation and mixtures are detected even for
   names that several clients replace at once.
2. Chat clients check the numbering, the content and the order of each author.
3. Others read slowly, stop reading, or leave in the middle of a request.
4. The cleanup task panics in every fifth run, and some commands hang.
5. After a warm-up, and again after the load, the test waits until no connection,
   request, chat member, command or temporary file is left. The descriptor count
   must not be higher and memory may differ by at most 48 MiB.
6. The number of commands must equal the number of acknowledged uploads.
7. SIGTERM arrives under load. The server must exit with 0 before the deadline.
   After a restart every acknowledged paste is read and compared.

| Variable | Meaning |
| --- | --- |
| RITSU_DEMO_SECONDS | Length of the main phase, default 5 |
| RITSU_DEMO_CLIENTS | Paste and chat clients, default 4 each |
| RITSU_DEMO_RESTARTS | Repetitions of step 7, default 2 |
| RITSU_DEMO_BACKEND, RITSU_DEMO_STEALING | Worker backend and work stealing of the server |
| RITSU_DEMO_DRIVER | I/O driver of the server in the service tests |

The [workflow](../.github/workflows/demo.yml) runs five minutes per driver on Linux.
Start it by hand for a longer run.

## Friction log

Impact is the author's judgment: high means a wrong or incomplete program is
likely, medium means a workaround was needed, low means an annoyance.

### Missing

| Impact | What | Workaround here | Suggestion |
| --- | --- | --- | --- |
| High | `serve` never tells the program about a failed connection. Malformed requests, handshake errors and timeouts are answered or dropped inside, and only a total appears in the `ServeReport` at the end. A service cannot log or count attacks | None. The log and the metrics have this gap | A callback in `ServeConfig` with the peer and the error |
| High | No way to run a section to its end if the caller is dropped. A cancelled rename still happens later, so the lock around it must outlive the request | `uninterrupted` in [store.rs](../crates/ritsu-demo/src/store.rs): `Spawner::current`, `spawn_wait`, `detach` and a oneshot | Such a function on `Spawner`. Owned guards for `RwLock` and `Mutex` would help as well |
| High | `Command::output` collects without a limit, so a child can exhaust memory | Discard the output | A limit, as `read_to_end` of ritsu-http has |
| Medium | A timeout kills the child but not its descendants. `process_group` is reachable through `as_std_mut`, but no method signals the group | None. Documented | `kill_group_on_drop`, `signal_group` |
| Medium | No count of live connections, although `serve` holds one | A wrapper for every stream, [tracked.rs](../crates/ritsu-demo/src/tracked.rs), which also has to be taken apart again before a WebSocket can be split | A gauge that can be read while serving |
| Medium | No count of live tasks per runtime or worker. `diagnostics::snapshot` has process totals of polls, but not tasks | Counters in the program. The test cannot see a leaked task that owns no connection | `Runtime::outstanding` |
| Medium | A divided WebSocket cannot be reunited or taken apart. The documentation of `WebSocket` tells a server to end TLS after `recv` returns None, but only `into_inner` of the undivided form allows that | The connection ends without `close_notify` | `Receiver::reunite` |
| Medium | A broadcast receiver learns of its lag only from its next receive. While its task waits for a slow socket, nobody notices, and the sender cannot tell either | `send_timeout` of the WebSocket | `Receiver::len`, or the largest lag on the sender |
| Medium | A shutdown has several stages, and each takes a duration fixed in advance. `ServeConfig::grace` is set before the server starts | Fixed shares of one deadline in [server.rs](../crates/ritsu-demo/src/server.rs) | A deadline shared by `serve`, a wait group and `shutdown_graceful` |
| Medium | A supervisor reports only the last failure of a child, after it ended | Log inside the child, count in the start function | An `on_restart` callback |
| Low | `RateLimiter` cannot say whether it is full, which decides if an idle client can be forgotten. `Limited::Queued` has no delay | A timestamp for each client | `available` |
| Low | `FileSystem` has no file locks and does not say that a directory can be opened and synced, which an atomic replace needs | `std::fs::File::try_lock`, and `open(dir).sync_all()` | Document it, or add `replace` |
| Low | No constants for 421 and 507, and `Status::new` returns an Option even for literals. Their reason phrase is empty | `unwrap_or` | A const constructor |
| Low | The setup function of `serve_with` does not get the address of the peer | Not needed so far | Pass it, for limits before a handshake |
| Low | `IoDriver` and `ExperimentalBackend` cannot be parsed from text, and `RuntimeBuilder` does not reveal its default number of workers | Two matches and `available_parallelism` | `FromStr` |

### Surprising

| Impact | What |
| --- | --- |
| High | `ChildSpec::new` allows five restarts per minute, and one exhausted child stops all others. The cleanup of temporary files could have stopped the command runners. It is documented, but an unattended service wants `limit: None` |
| Medium | A connection costs one task, and so does any detached section. The capacity must cover all listeners and those sections, or `spawn_wait` inside a connection can wait for itself. `Config::check` computes this by hand |
| Medium | Shutdown takes a full second, measured 1.1 s, whenever a client keeps an idle connection open and does not close it. This is `drain_timeout`, whose documentation speaks of discarding input |
| Medium | macOS takes a connection out of the backlog before accept fails with EMFILE, so `serve` loses clients that would otherwise wait. 22 of 60 were lost with a limit of 48 descriptors. The kernel does this, but nothing warns of it. The connection limit must stay below the descriptor limit |
| Low | `signal::shutdown` cannot see a second Ctrl-C and leaves both signals ignored, so a stuck shutdown cannot be interrupted. Two `Signal` values are needed for a program with a drain |
| Low | `close(CloseCode::NORMAL)` does not compile. It needs `CloseFrame::from`, because the parameter is `Into<Option<CloseFrame>>` |
| Low | Reading a `fs::File` into a slice needs `AsyncRead::read(&mut file, ..)`, while writing a slice needs `AsyncWrite::write`. The inherent `write_all` takes a vector and hides the one of the trait |
| Low | `Headers::has_token` ignores case, so it is not correct for the ETags in If-None-Match. The demo only creates numeric ones |

### Verbose

- A WebSocket behind ritsu-http takes about 40 lines before the first message:
  build an `UpgradeRequest`, convert a rejection to a `Response` with its headers,
  convert the accepted headers, upgrade, take the stream apart, wrap it. Every
  program copies them from the example. A function from `Exchange` to `WebSocket`
  would remove them.
- Each crate has its own error, and none converts into another. The code is full of
  `map_err(Error::other)`. `SpawnError` owns the future, so `?` rarely works.
- Two listeners need two calls of `serve_with` with different stream types, a join
  and a rule for the case that one fails.
- Running a supervised child on a worker needs a wrapper that turns a rejected
  spawn, a panic and an error into one type.

### Undocumented

- The [guide](guide.md) said that there was no HTTP, TLS, process handling, signals
  or task locals. It still does not introduce them, nor streams, supervisors and
  WebSocket. This change removes the wrong statements only.
- The status of the response when a handler fails before it answered. It follows
  from the last failed read of the body, not from the error that the handler
  returns: 413 after `read_to_end`, 408 after a timeout, 400 for bad chunks,
  otherwise 500. A handler that reads in pieces has to answer 413 itself.
- How to load PEM files. The examples generate certificates in memory.
  `ritsu_tls::rustls::pki_types::pem::PemObject` does it without another crate.
- That `process_group(0)` is needed to keep Ctrl-C away from children during a
  drain.

### What worked well

Graceful shutdown of HTTP, cancellation rules in every method's documentation, the
body limits and rates, `Transport` for code that is generic over TLS, `select!`
with borrowed state, and `watch::send_modify` in a destructor. All request
smuggling attempts were refused without any work in the application.

### Library bugs

No corruption, stall, leak or lost paste was found. One defect remains:

A divided WebSocket over TLS always ends as a truncated TLS stream, because
nothing in `Receiver` or `Sender` reaches the stream after the closing handshake.
To reproduce, start the demo with `--https`, upgrade `/chat?name=a` over a
`TlsStream`, send an empty masked close frame and read until the end. The answering
close frame arrives, and then the read fails with `UnexpectedEof`, "peer closed
connection without sending TLS close_notify". Location: `finish` and the
destructor of `Half` in [split.rs](../crates/ritsu-ws/src/split.rs), which could
call `close_write` after the last frame of a server.

### Runs

On an M-series Mac with a load average near 300, all with the debug build unless
noted. Nothing has run on Linux yet. Only Clippy has checked that target.

| Run | Result |
| --- | --- |
| 150 s per driver | Worker driver: 6157 uploads, 4073 downloads, 246114 chat messages and 921 rude disconnects. 18 descriptors before and after, 18960 and 17072 KiB resident. The reactor driver passed too |
| 8 s for each driver, the five other backends, work stealing off and on | All 20 passed |
| Release build, 12 shutdowns under load per driver | All 24 exited with 0 within 1.6 s of a 10 s limit. Every acknowledged paste was intact |
