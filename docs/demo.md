# Demo service

[ritsu-demo](../crates/ritsu-demo) stores pastes and runs a chat room. It uses
only public APIs of ritsu, ritsu-http, ritsu-tls and ritsu-ws, to find out what
is missing when they are used together. The [friction log](#friction-log) is the
result. The [service trial](service-trial.md) adds `GET /summary.json`, with a
blocking size calculation and an optional loopback quota lookup.

```sh
cargo +stable run --release --locked -p ritsu-demo --features service
curl -T Cargo.toml http://127.0.0.1:8080/pastes/manifest
curl http://127.0.0.1:8080/pastes/manifest
curl http://127.0.0.1:8080/metrics
```

`ritsu-demo --help` lists the options. The `service` feature keeps the optional
features of ritsu out of the tests of other crates, since Cargo unifies features
in workspace builds. With `--features unstable-h2` the same route handler also
serves HTTP/2 on the TLS listener via ALPN. Cleartext remains HTTP/1.1; chat
uses HTTP/1.1 Upgrade, not extended CONNECT. This is the [one-server trial](one-server.md),
not a production recommendation.

## Behavior

| Topic | Choice |
| --- | --- |
| Upload | Streamed to a temporary file, synced, renamed under the index lock, then the directory is synced. Only then is it acknowledged |
| Download | Opened under a read lock, so ETag, length and content belong together. A later replacement does not affect it |
| Names | 1 to 64 letters, digits, `-` and `_`. Nothing is decoded, so nothing can leave the directory |
| Sizes | Announced lengths are refused before the body is read, chunked bodies while they arrive. Paste, store and paste count are limited |
| Browsers | Unknown Host or a foreign Origin gets 421. This covers DNS rebinding and forged requests |
| Network | Loopback by default. Another address needs `--allow-host`. There is no authentication |
| Chat | Numbered lines from a broadcast channel with 256 messages of history. The first three gaps are announced. The fourth gap closes the connection with `POLICY`; a blocked send times out after 10 s without taking a byte |
| Limits | One token bucket per address for requests and another for chat messages. IPv6 clients share one per /64. `--rate 0` disables them; the maximum rate is 1,000,000,000 per second (one token per nanosecond) |
| Command | `--hook` runs once per stored paste, without a shell, with an empty environment except PATH, PASTE_NAME and PASTE_SIZE. After the timeout, SIGKILL for the command and all descendants in its process group. A background process that keeps stderr open counts as running. The first 512 bytes of stderr are logged. A full queue delays uploads |
| Cleanup | A supervised task deletes files of abandoned uploads and expired pastes |
| Log | JSON lines on stderr. A task local adds the request id, also to the command it caused. A full queue drops lines and counts them; a batch whose write fails also counts. A slow write stays pending during service, and the server's existing shutdown deadline bounds draining |

The first SIGTERM or SIGINT starts the shutdown. `--drain-ms` bounds it. Requests
get 70 percent, then 10 for those that are cut off to be destroyed. Commands may
use up to 90 and the workers the rest. A request that blocks its worker cannot be
cut off. The process then exits up to 500 ms after the limit and names the worker
on stderr. Log lines can be missing in that case, because the task that writes
them may wait for the same worker. The exit code
is 0 if everything finished, 3 if something was cut off and 130 after a second
signal.

An operation that was acknowledged survives a restart. One that was cut off may
or may not have taken effect. A command can be lost in a crash, because its queue
is in memory.

## Tests

```sh
cargo +stable test -p ritsu-demo --features service
RITSU_DEMO_SECONDS=300 cargo +stable test --release -p ritsu-demo --features service --test load -- --nocapture
# On an idle machine: exit within 100 ms of the limits beside a blocked thread.
RITSU_DEMO_STUCK_RUNS=100 RITSU_DEMO_STUCK_MARGIN_MS=100 cargo +stable test --release \
  -p ritsu-demo --features service --test service -- blocked_thread --nocapture
```

The [service tests](../crates/ritsu-demo/tests/service.rs) start the binary for
the selected feature. Checks also replays them with `unstable-h2` and uses
[curl](../scripts/one-server.py) to check paste operations over both negotiated versions. The [load test](../crates/ritsu-demo/tests/load.rs) runs with two and four server workers, using the runtime defaults for scheduling and I/O.

1. Paste clients upload, replace, read and delete over HTTP and HTTPS. A body
   names its own seed and length, so truncation and mixtures are detected even for
   names that several clients replace at once.
2. Chat clients check the numbering, the content and the order of each author.
3. Others read slowly, stop reading, or leave in the middle of a request.
4. The cleanup task panics in every fifth run, and some commands hang.
5. After a warm-up, and again after the load, the test waits until no connection,
   request, chat member, command, task or temporary file is left. The descriptor count
   must not be higher and memory may differ by at most 48 MiB.
6. The number of commands must equal the number of acknowledged uploads.
7. SIGTERM arrives under load. The server must exit with 0 before the deadline.
   After a restart every acknowledged paste is read and compared.

| Variable | Meaning |
| --- | --- |
| RITSU_DEMO_SECONDS | Length of the main phase, default 5 |
| RITSU_DEMO_CLIENTS | Paste and chat clients, default 4 each |
| RITSU_DEMO_RESTARTS | Repetitions of step 7, default 2 |

[CI](ci.md) runs five minutes per server size on Linux. Start the
[workflow](../.github/workflows/demo.yml) by hand for a longer run.

## Friction log

Impact is the author's judgment: high means a wrong or incomplete program is
likely, medium means a workaround was needed, low means an annoyance.

### Resolved in ritsu-http

| Was | Now |
| --- | --- |
| `serve` never told the program about a failed connection | `Monitor::with_events` queues each failure with the peer, the stage and the error. The service logs and counts failed handshakes and malformed requests |
| No count of live connections. Every stream needed a wrapper | `Monitor::stats` |
| Shutdown took a full second if any client kept an idle connection | Only if its last response is younger than `drain_timeout` |
| A handler that reads in pieces had to check the length itself, and nothing described the status of a failed handler | `Exchange::limit_body`, and a description at `ServerConnection::run` |
| No constants for 421 and 507, no const constructor | Constants and `Status::from_static` |
| `has_token` was the only way to look for an ETag and ignored case | `Headers::matches_etag` |
| Slow readers could hold a connection, as long as they took a byte now and then | `ServerConfig::min_response_rate` |
| Nothing warned that macOS loses waiting clients without descriptors, or that the setup function can ask the stream for the peer | Documented at `ServeConfig` and `serve_with` |

### Missing

| Impact | What | Workaround here | Suggestion |
| --- | --- | --- | --- |
| Medium | A broadcast receiver learns of its lag only from its next receive. While its task waits for a slow socket, nobody notices, and the sender cannot tell either | `send_timeout` of the WebSocket | `Receiver::len`, or the largest lag on the sender |
| Medium | A shutdown has several stages, and each takes a duration fixed in advance. `ServeConfig::grace` is set before the server starts | Fixed shares of one deadline in [server.rs](../crates/ritsu-demo/src/server.rs) | `ServeConfig::abort` now ends the grace period at any time. The runtime still takes durations |
| Low | `RateLimiter` cannot say whether it is full, which decides if an idle client can be forgotten. `Limited::Queued` has no delay | A timestamp for each client | `available` |
| Low | `FileSystem` has no file locks and does not say that a directory can be opened and synced, which an atomic replace needs | `std::fs::File::try_lock`, and `open(dir).sync_all()` | Document it, or add `replace` |
| Low | `RuntimeBuilder` does not reveal its default number of workers | `available_parallelism` | Expose the default |

### Resolved

| Finding | Now | Used in |
| --- | --- | --- |
| Unlimited `Command::output` | `output_limited(limit, Overflow)` | [hook.rs](../crates/ritsu-demo/src/hook.rs) |
| Descendants survive a timeout, and `process_group(0)` was undocumented | `new_process_group` with `kill_on_drop`, and `signal_group`. See [process groups](os.md#child-processes) | hook.rs |
| No section that outlives its caller | `Spawner::shield` and `RemoteTask::detach_on_drop` | [store.rs](../crates/ritsu-demo/src/store.rs) |
| No owned guards of `RwLock` | `read_owned`, `write_owned` and `try_` forms | store.rs |
| An exhausted child stopped its siblings by default | No limit unless `ChildSpec::give_up_after` asks for it | [server.rs](../crates/ritsu-demo/src/server.rs) |
| Only the last failure of a child was reported | `Supervisor::on_restart` | server.rs |
| A wrapper for children on workers | `Supervisor::add_spawned` | server.rs |
| A second Ctrl-C was lost | `signal::Termination` | server.rs |
| No count of live tasks | `outstanding_tasks` and `outstanding_on` | `ritsu_tasks` in the metrics, checked by the load test |

### Surprising

| Impact | What |
| --- | --- |
| Medium | A connection costs one task, and so does any detached section. The capacity must cover all listeners and those sections, or `spawn_wait` inside a connection can wait for itself. `Config::check` computes this by hand |
| Low | Reading a `fs::File` into a slice needs `AsyncRead::read(&mut file, ..)`, while writing a slice needs `AsyncWrite::write`. The inherent `write_all` takes a vector and hides the one of the trait |

### Verbose

- Each crate has its own error. Those of ritsu-ws convert into `io::Error` and the
  error of ritsu-http, others do not convert. `SpawnError` owns the future, so `?` rarely works.
- Two listeners need two calls of `serve_with` with different stream types, a join
  and a rule for the case that one fails. ritsu-http now documents the pattern.

### Undocumented

- The [guide](guide.md) said that there was no HTTP, TLS, process handling, signals
  or task locals. It still does not introduce them, nor streams and
  supervisors.
- How to load PEM files. The examples generate certificates in memory.
  `ritsu_tls::rustls::pki_types::pem::PemObject` does it without another crate.

### What worked well

Graceful shutdown of HTTP, cancellation rules in every method's documentation, the
body limits and rates, `Transport` for code that is generic over TLS, `select!`
with borrowed state, and `watch::send_modify` in a destructor. All request
smuggling attempts were refused without any work in the application.

### Library bugs

No corruption, stall, leak or lost paste was found. One defect was found and
fixed: a WebSocket over TLS always ended as a truncated TLS stream. Now the end of
a connection includes `close_notify`.

### Runs

On an M-series Mac with a load average near 300, all with the debug build unless
noted. Nothing has run on Linux yet. Only Clippy has checked that target.

| Run | Result |
| --- | --- |
| 150 s per driver | Worker driver: 6157 uploads, 4073 downloads, 246114 chat messages and 921 rude disconnects. 18 descriptors before and after, 18960 and 17072 KiB resident. The reactor driver passed too |
| 8 s for each driver, work stealing off and on | All passed |
| Release build, 12 shutdowns under load per driver | All 24 exited with 0 within 1.6 s of a 10 s limit. Every acknowledged paste was intact |
