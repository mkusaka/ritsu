# Public API review before 1.0

**Settle admission and worker placement before freezing signatures.** A caller can recover a rejected future today, and a caller can pin work to a worker. Neither promise can disappear in a compatible update. Keep the [stage 2 switch](task-core-stage2.md) signature-preserving; make any breaking changes separately after the comparison. The owner accepted all five recommendations on 2026-12-29.

## Decisions

Items 1–3 are scheduled **after** replacement of the task core. Items 4 and 5 are in effect (0205 and 0206). The findings below describe the pre-change API.

1. What replaces fallible `spawn`? Keep an explicit fallible submission path that returns the future, even if ordinary `spawn` returns only a handle.
2. Should applications choose workers? Retire the worker-specific calls together across the runtime and the hyper adapter after the switch. Never silently ignore a pin.
3. Which cancellation handle survives? Keep `abort_handle` alone on the new core.
4. May configuration grow in a minor release? Yes. Reserve that right now and show how to customize defaults without struct literals.
5. Is rustls part of the TLS contract? Yes. Keep the re-export and treat incompatible public type changes as breaking.

For item 4, start with `let mut cfg = ritsu_http::ClientConfig::default();` and assign fields such as `cfg.max_connections = 32;`. Use `..` when matching reports. In addition to the eight types below, the same rule covers HTTP `BodyRate`, HTTP/2 `settings::Peer`, WebSocket `ServerOptions`, runtime `ChildSpec` (start with `ChildSpec::new(restart)`), `Report`, `Restarting`, diagnostics `Snapshot` and the three ring reports `RecoveryStatus`, `RecoveryDetails` and `Retirement`. These are policy settings or observations that can gain independent fields. Fixed values such as `RestartLimit` (count and window) and `Backoff` (a capped geometric sequence) keep their literal form.

## Before the freeze: 2026-12-30

At `ff09a852` all 18 definitions in 0205 have `#[non_exhaustive]`: ten settings start with `Default`, `ChildSpec` has `new`, and seven observations are outputs. Builders with private fields already prevent external literals. `ritsu_tls::rustls` remains public; the [release check](one-zero.md#api-comparison) covers dependency identity separately from signatures.

Three smaller findings below are closed. `Limited` now propagates through `?` with the retry delay intact (0332). `ClientResponse` supports `unwrap_err` even for a stream without `Debug`; only the numeric status prints (0333). The [upgrade example](../crates/ritsu-ws/src/http.rs) maps the configured public scheme explicitly (0334). Cancelling `Client::get` cannot retract a request. For a pooled response, cancelling `read` loses nothing, but `read_to_end` discards its accumulated bytes; `finish_request` can resume.

## Accepted for the 1.0 freeze: 2027-01-02

The owner accepted [decisions 0480–0483](decisions.md#decisions): distinct
owned and borrowed file writes, typed HTTP timeout phases, the HTTP client's
`write_stall_timeout`, and opaque `runtime::JoinKey` on both cores. These
changes landed in `706f4478`; see [migration examples](coming-from-tokio.md#updating-an-earlier-ritsu). They do not wait for the core replacement.

## Five first programs: ranked proposals

Only the JSON-bytes helper is an undecided addition for the first programs;
recommend **no for 1.0**. Keep the TCP shortcut deferred. The last two rows
are recipes, not API gaps. Rank reflects the cost of a mistake, then repeated
caller code. See the [first programs](coming-from-tokio.md#first-programs).

| Rank and task | Before | After or proposal | Decision or recommendation |
| --- | --- | --- | --- |
| 1. Copy: distinguish owned and borrowed writes | `file.write_all(bytes).await?;` or `Transfer::new(&buf[..n]).write_all(&mut file).await?;` | `file.write_all_owned(bytes).await?;` or `file.write_all(&buf[..n]).await?;` | Accepted: borrowing reads naturally, and moving a `Vec` still avoids a copy. Existing by-value calls must rename the method; borrowed calls copy the slice for one cursor job. `Transfer` stays available for progress tracking and resuming on cancellation-safe sinks. Cancelling a file write cannot roll it back. |
| 2. JSON: distinguish an application timeout from a protocol timeout | `Error::Timeout("metadata")` | `Error::Timeout(Phase::Application("metadata"))` | Accepted: a dependency named `"connect"` is no longer mistaken for the client's connect deadline. String constructors and patterns change; `Error::Timeout(_)` and the display text stay the same. A handler that wants a JSON 504 must still send it. |
| 3. JSON: avoid repeated header construction | `Response::new(status).header("content-type", "application/json")?.body(bytes)` | Proposed: `Response::json_bytes(status, bytes)` | **Open; no for 1.0.** Name a real caller with recurring header mistakes before adding a constructor that neither validates nor serializes JSON. |
| 4. Relay: specialize the common TCP split | `socket.into_split(TcpStream::into_split)` | Proposed: `socket.into_tcp_split()` | **No; keep deferred.** One shorter call does not justify a method per transport. Keep the explicit splitter for TLS and custom streams. |
| 5. HTTPS: bound a batch | `if jobs.len() == 8 { jobs.join_next().await; }` plus spawn and final drain | `ritsu::future::buffered(requests, 8.try_into().unwrap()).await` | **Yes to the existing recipe, no new API.** Use for a finite batch if retaining results is acceptable. Keep status checks and body consumption inside each future. |
| 6. Chat: keep a signal across accepts | `let mut stop = std::pin::pin!(signal::ctrl_c());` then `result = &mut stop` | `let mut stop = signal::Termination::new()?;` then `result = stop.recv()` | **Yes to the existing recipe when SIGTERM should also stop the server.** Keep Ctrl-C alone for SIGINT only. No new shutdown helper. |

## Owner choices

Only the rows marked accepted are decided. The [release checklist](one-zero.md#decisions-only-the-owner-can-make) collects what needs an owner. Costs come from callers and signatures.
The [Mini-Redis port](mini-redis-port.md#original-findings-ranked-by-caller-risk-and-repeated-work)
adds a real caller for submission errors and scoped clocks. `SpawnErrorKind`
now implements `Display` and `Error` (decision 0467); this does not change the accepted
future-recovery contract or the scheduled admission changes.

| Question | Decision or recommendation | Cost |
| --- | --- | --- |
| What key can a user store for `JoinSet`? | Accepted: `runtime::JoinKey`. `let key: verus_memory::Key = jobs.spawn(work())?;` → `let key: ritsu::runtime::JoinKey = jobs.spawn(work())?;`. Both cores hide the arena type without changing its stale-key rules. | Inferred key uses are unchanged. Explicit arena-key annotations or helper-specific operations break; `future::Key` still cannot be used here. |
| Should `Events::try_recv` distinguish empty from closed? | Keep `Option` for this best-effort monitor and document that both yield `None`; await `recv` for definitive closure. | Poll-only consumers need another shutdown signal, unlike users of `channel::Receiver::try_recv`. |
| How are HTTP timeout phases matched? | Accepted: `matches!(err, Error::Timeout("connect"))` → `matches!(err, Error::Timeout(Phase::Connect))`. Keep a wildcard arm when matching the non-exhaustive `Phase`. | Only phase-specific matches and constructors change; see the application example above. |
| Should write limits share a name? | Accepted: `cfg.write_timeout = limit` → `cfg.write_stall_timeout = limit` for `ConnectionConfig`, since progress in either direction counts. Server `write_timeout` and WebSocket `send_timeout` are unchanged. | Client field accesses and configuration adapters change; the type, default and timer behavior stay the same. |
| Does rate configuration need a checked constructor? | Keep the two existing constructors and validate a nonzero period at configuration load time. | Each loader must check it or risk a panic; no extra constructor to maintain. |
| Which features get compatibility guarantees? | Freeze the supported sets in [api-diff.py](../scripts/api-diff.py), excluding `internals`, `test-clock` and `unstable-*`. | Consumers of excluded features must pin revisions; both TLS provider paths still need testing. |

### Scope of the second pass

Stable rustdoc on macOS with the combined supported options (default TLS provider) listed 249 runtime, 53 HTTP, 32 HTTP protocol, 18 TLS, 35 WebSocket and 5 compatibility item links in `all.html`. This counts links ending in `.html`, not methods. Source review included the shared HTTP parser types, TLS transport halves, WebSocket refusal and split operations, and the adapter directions (`Compat` wraps Ritsu I/O; `FromTokio` and `FromFutures` do the reverse). `UnsplitHalf` is needed to name a transport associated type, not a second way to construct a stream. Unlike a detached Tokio task, work submitted through `HyperExecutor` is cancelled when the last executor clone drops. Keep that ownership explicit. This is not a check of every feature combination or platform.

## Findings by cost of leaving the API unchanged

This is the original inventory, not the remaining work list. The order reflects the scope of caller changes, not measured frequency. **Breaks** refers to the proposed change. Source paths start at `crates/`. Decisions refer to the [decision log](decisions.md).

| Item | Code reference | What the caller encounters | Smallest change | Breaks | When |
| --- | --- | --- | --- | --- | --- |
| ritsu: `spawn` and `SpawnErrorKind` | `ritsu/src/runtime.rs:378`, `ritsu/src/runtime.rs:944`, `ritsu/src/runtime/spawn_error.rs:5`, `ritsu/src/runtime/spawn_error.rs:57` | Callers can match `Full`, `Closed` and `InvalidWorker` exhaustively and recover the future with `into_inner`. A handle-only return loses that recovery path; removing worker IDs also affects matches. | Move the current fallible contract to `try_spawn` if `spawn` changes. Make the remaining rejection kinds non-exhaustive before adding scope limits. | Yes: result handling and exhaustive matches | before 1.0 |
| ritsu: placement and capacity | `ritsu/src/runtime.rs:459`, `ritsu/src/runtime.rs:477`, `ritsu/src/runtime.rs:523`, `ritsu/src/runtime.rs:544`, `ritsu/src/runtime.rs:845`, `ritsu/src/runtime/builder.rs:65` | `new` budgets tasks **per worker**. `with_work_stealing` and the builder both enable stealing of unstarted jobs only. Neither means that a running task can migrate. A global limit with the same numeric argument would change admission. | Retire the stealing constructor along with the builder's `work_stealing` and `io_driver` switches. Remove both placement families including their wait variants. Give a runtime-wide limit a distinct name and unit. | Yes: calls and capacity assumptions | before 1.0 |
| ritsu-compat: `HyperExecutor::on_worker` | `ritsu-compat/src/hyper.rs:214`, `ritsu-compat/src/hyper.rs:234`, `ritsu-compat/examples/https_client.rs:133` | The example pins both consumer and connection. The adapter calls `spawn_on`; a bad index rejects work rather than failing construction. Deleting only the runtime method strands the adapter. | Preserve decision 0122 on the current core. Migrate the example to `new` and ordinary submission when retiring pinning, then remove the adapter constructor in the same release. | Yes: explicit placement users | before 1.0 |
| ritsu: two abort handles | `ritsu/src/runtime/reply.rs:171`, `ritsu/src/runtime/reply.rs:187`, `ritsu/src/runtime/join_set.rs:67`, `ritsu/tests/spawn.rs:459` | `compact_abort_handle` needs mutable access and can allocate a relay; both forms return `AbortHandle`. Users choose a storage strategy the new core explicitly drops (0145). | Remove the compact spelling on both `RemoteTask` and `JoinSet` after migration. Keep the ordinary weak handle. | Yes: compact callers | before 1.0 |
| ritsu-http: configuration and reports | `ritsu-http/src/client.rs:25`, `ritsu-http/src/server.rs:36`, `ritsu-http/src/pool.rs:29`, `ritsu-http/src/serve.rs:29`, `ritsu-http/src/serve.rs:101` | A program can list every timeout in `ConnectionConfig`, `ServerConfig`, `ClientConfig` or `ServeConfig`, or destructure every `ServeReport` counter. Another field breaks such callers. | Follow `Stats` (`ritsu-http/src/monitor.rs:63`): mark these structs non-exhaustive. Show `let mut cfg = ClientConfig::default();` followed by field assignment. | Yes: external literals, including update syntax, and complete patterns | before 1.0 |
| ritsu-http-proto: `Limits` | `ritsu-http-proto/src/parse.rs:16`, `ritsu-http-proto/src/parse.rs:32`, `ritsu-http/src/proto.rs:9` | A parser user can construct all seven fields directly. Adding another HTTP/1 parsing budget would break literals through both crate paths. These are the same type, not two configurations. | Mark the definition non-exhaustive once. Keep `Default` and public field assignment through both paths. | Yes: literals and complete patterns | before 1.0 |
| ritsu-ws: `Config` and `frame::Limits` | `ritsu-ws/src/session.rs:32`, `ritsu-ws/src/session.rs:74`, `ritsu-ws/src/frame.rs:64`, `ritsu-ws/src/frame.rs:71` | Session options mix heartbeat, buffers and deadlines. The nested frame and message bounds can also be constructed independently. Protecting only the outer type still freezes the inner fields. | Make both non-exhaustive and customize defaults by assignment. No builder needed. | Yes: literals and complete patterns | before 1.0 |
| ritsu-tls: rustls types in signatures | `ritsu-tls/Cargo.toml:28`, `ritsu-tls/src/lib.rs:14`, `ritsu-tls/src/handshake.rs:37`, `ritsu-tls/src/handshake.rs:155` | `Connector::new` accepts `Arc<ClientConfig>` and `Accepting::client_hello` returns a borrowed `ClientHello`. A separately resolved incompatible rustls version does not supply interchangeable types. | Use `ritsu_tls::rustls` in consumer examples and flag incompatible upgrades in release review. Do not mirror the config types. | No: guidance only | before 1.0 |
| ritsu: `RateLimiter::new` and `with_clock` | `ritsu/src/time/rate.rs:121`, `ritsu/src/time/rate.rs:132` | Capacity must be nonzero by type, but a zero refill period from configuration reaches an assertion. A configuration loader must validate it before construction. | Add a checked constructor returning `Option` for the configurable clock path; share validation with the existing constructors. | No: additive | may wait |
| ritsu: `Limited` | `ritsu/src/time/rate.rs:83`, `ritsu/src/time/rate.rs:87`, `ritsu/src/time/rate.rs:188`, `ritsu/src/time/rate.rs:213` | `acquire` returns an error implementing `Error`; `try_acquire` returns `Limited` without it. Only the latter needs manual conversion to propagate into `Box<dyn Error>`. | Implement `Display` and `Error` for `Limited`; retain the retry information. | No | may wait |
| ritsu-http: `ClientResponse` | `ritsu-http/src/pool.rs:332`, `ritsu-http/src/pool.rs:507`, `ritsu-ws/src/http.rs:93` | `client.get(url).await.unwrap_err()` requires `Debug` on the success type. `ClientResponse` lacks it, unlike the WebSocket refusal wrapper. | Add a manual `Debug` with just the type name and status, no stream bound, URL, headers or body (0088). | No | may wait |
| ritsu-http and ritsu-ws: `Scheme` | `ritsu-http/src/url.rs:7`, `ritsu-ws/src/handshake.rs:122`, `ritsu-ws/src/handshake.rs:182`, `ritsu-ws/src/lib.rs:17` | Both spell the variants `Http` and `Https`, but an HTTP origin's scheme is not directly usable in `OriginPolicy::SameOrigin`. The HTTP integration is optional. | Show an explicit two-arm match in the integration example. Do not require HTTP for standalone handshakes. | No | may wait |
| ritsu-http and ritsu-tls: open `Connect` and `Transport` traits | `ritsu-http/src/pool.rs:70`, `ritsu-tls/src/http.rs:47`, `ritsu-tls/src/transport.rs:24`, `ritsu-tls/src/transport.rs:53` | A custom connector supplies a `Send` future and a stream. A transport supplies two halves. Adding required methods or tighter bounds breaks implementors; sealing `Connect` would exclude the separate TLS implementation. | Keep the contracts small. Prefer provided methods for extensions, as with `AsyncRead::read_append` (`ritsu/src/io.rs:402`). | No | leave |
| ritsu: dropping a remote task | `ritsu/src/runtime/reply.rs:113`, `ritsu/src/runtime/reply.rs:237`, `ritsu/src/runtime/shield.rs:23` | A Tokio user discarding a successful handle requests cancellation here. `detach` gives up observation immediately; `detach_on_drop` still permits awaiting the result. | Keep the warning and both operations. They differ in when observation ends (0047). | No | leave |
| ritsu-tls: provider selection | `ritsu-tls/Cargo.toml:8`, `ritsu-tls/src/config.rs:14`, `ritsu-tls/src/lib.rs:8` | Adding `ring` without disabling defaults still selects AWS-LC. Root helpers require a provider. An all-features build therefore does not exercise the ring-only path. | Keep the documented precedence and compile-time check (0062). | No | leave |
| ritsu: `internal` | `ritsu/src/lib.rs:45`, `ritsu/src/internal.rs:7`, `ritsu/src/internal.rs:19`, `ritsu-core-proto/Cargo.toml:43` | All-features documentation exposes reactor shutdown and budget controls. The prototype opts into `internals`; ordinary callers should not depend on those controls. | Keep the gate and the stability exclusion in [0120](decisions/0120-one-home-per-name.md). | No | leave |

## Evidence and limits

At `1307ac67`, generate the inventory with stable Rust 1.101.0:

```sh
cargo +stable doc --locked --no-deps --all-features -p ritsu -p ritsu-http -p ritsu-http-proto -p ritsu-tls -p ritsu-ws -p ritsu-compat
```

The `target/doc/<crate>/all.html` lists on macOS contained 282, 53, 50, 18, 38 and 5 entries respectively in command order. These count rustdoc list entries, not methods or every re-export. The review follows methods, trait implementations and feature gates in source. For example, the `RemoteTask` alias page omits `compact_abort_handle`, but the integration test at `ritsu/tests/spawn.rs:459` calls it.

The targeted `spawn` tests and the hyper adapter's `executor_owns_and_rejects_tasks` test exercise the present implementation, not the proposed migration. The compatibility costs above are source-based judgments, not proofs or performance results. This is not a feature matrix or a Linux-only API inventory. The [service trial](service-trial.md) already documents task budgets, shared blocking jobs, streaming, handler errors and retries. HTTP/2 facade and limits belong to the [HTTP/2 design](http2-design.md).
