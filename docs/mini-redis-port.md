# Mini-Redis on Ritsu

Mini-Redis runs on the present Ritsu core in two forms: native, and a smaller
migration that keeps Tokio's synchronization, `select!` and I/O utilities.
Both use Ritsu for task execution, TCP, timers and Ctrl-C. Neither starts a
Tokio runtime. The [trial crate](../examples/mini-redis/README.md) is not
published. This is evidence for the roadmap's external-application condition,
not a claim about production Redis, the replacement core or throughput.

The [follow-up](#follow-up) closes the rejection diagnostic and fixes the
port's command-first subscription loop without changing Ritsu's `select!`
default. The [migration guide](coming-from-tokio.md) collects the recipes.

## Comparison

The control is the default application at upstream revision
[`3d93b42bc363220f85af4fc9e1bebd35b588a4a3`](https://github.com/tokio-rs/mini-redis/tree/3d93b42bc363220f85af4fc9e1bebd35b588a4a3),
with its original MIT license. The port starts from present core
`a89fb573396d13755f4662d7596c550fbf175a059e27fccc7f8a3b590281acff`.
The criteria were to preserve all upstream test cases and assertions, keep
wire behavior and the 250-connection limit, test graceful shutdown, and use
no new runtime API. The native arm must not use `ritsu-compat`; the other arm
must preserve upstream utilities where they can run without a Tokio driver.

| Application Rust source | Upstream | Native | Compat |
| --- | ---: | ---: | ---: |
| All production `src/` | 1,618 | 1,724 (+106; 6.6%) | 1,691 (+73; 4.5%) |
| Connection and write buffer | 100 | 142 (+42) | 104 (+4) |
| Server orchestration (library) | 115 | 146 (+31) | 152 (+37) |
| Database | 162 | 162 (0) | 162 (0) |

These are the initial port counts at `5aa549de`: physical nonblank,
non-comment `.rs` lines on each arm's active
paths before macro expansion. Do not count `#[cfg]` lines, inactive items or
modules, tests, examples or manifests. `compat` saves 33 lines versus native:
mainly the buffer, partly offset by the longer owned semaphore spelling.
Protocol parsing and command semantics are shared, not forked. The upstream
optional OpenTelemetry exporter and unfinished chat example are out of scope.

## Original findings, ranked by caller risk and repeated work

| Rank | Tokio → port | Smallest follow-up and fit with the [API review](api-review.md) |
| --- | --- | --- |
| 1. Task submission and ownership | `tokio::spawn(f)` starts detached, with ambient runtime and no rejection to handle. Ritsu needs a `Spawner`, wait-or-refuse policy and an explicit detach or retained join. `SpawnError<F>` can carry a `Send` but not `Sync` future, so the handler's `?` into `Box<dyn Error + Send + Sync>` does not compile. The port converts rejection into an I/O error and deliberately discards the future at its application boundary. `BufferedClient::buffer` now returns `Result`. | Keep accepted item 1 (future recovery) and the drop-to-cancel rule. Give `SpawnErrorKind` `Display` and `Error` so callers can write `.map_err(|e| e.kind())?`, or keep this as a documented recipe if another caller doesn't need it. No extra spawn family, placement feature, or cancellation handle. |
| 2. Selection order | Tokio polls a varying first branch unless biased; Ritsu always starts at the top. The port puts shutdown first and the socket command branch ahead of pub/sub output, so persistent socket readiness can favor commands; the tests do not establish fairness under a sustained flood. The existing `Some(..)` pattern still disables an empty subscription stream. | Put the tie and starvation warning next to the Tokio migration example. If a workload needs it, prototype a rotating poll order separately; do not change the current default silently. No overlap with accepted items 2–3. |
| 3. Worker time in tests | Tokio's `time::pause()` affects its test runtime's tasks. Ritsu uses `time::now()` and `Timer::at(when)` instead of `Instant::now()` and `sleep_until`, and `TestClock::scope` does not propagate at spawn. The TTL fixture explicitly scopes both the purge task and the handlers; the watchdog uses real time. `#[ritsu::test]` alone is local and does not provide a worker `Spawner`. | Document a worker-based TCP test with explicit scope and a real watchdog. Keep `test-clock` off the stable feature list per the review. Do not add ambient inheritance, a test macro option or another timer name just for this port. |
| 4. Buffered TCP I/O | Upstream `BufWriter` + `read_buf(BytesMut)` becomes `append_some(&mut socket, &mut Vec, limit)` plus a read cursor and a small write buffer that coalesces headers but bypasses itself for large bulk values. Compat keeps the upstream writer and byte buffer with one `Compat::new` at the stream boundary. | Show the compat route for existing buffered protocols. If a second native protocol needs this too, prototype one bounded writer with explicit flush and partial-write semantics, consistent with the review's owned/borrowed write naming. No generic `BufMut` or typed writer family from one example. |
| 5. TCP address convenience | Tokio accepts a generic async `ToSocketAddrs` for bind/connect. Ritsu binds synchronously to a `SocketAddr` and splits numeric connect from hostname resolution/racing. The port preserves ordered fallbacks via `std::net::ToSocketAddrs` on Ritsu's blocking pool; it requires a `Send + 'static` address (the CLI passes an owned string), and even numeric addresses use that pool. | Document when to use literal `bind`, numeric `connect` or `connect_host`, and what its explicit resolver, attempt limit and racing policy imply. No second address trait or implicit timeout. |
| 6. Channels and stream aggregation | Ritsu MPSC `recv` uses `Result`, not `Option`; oneshot is still awaited directly. Broadcast moves `Arc<Bytes>` instead of `Bytes`, changes the lag error path and lacks endpoint `Debug`. The application shallow-clones `Bytes` and retains runtime-independent `tokio-stream::StreamMap` in both arms. | Show the receive/closed/lag mappings and the existing broadcast stream adapter. Leave `Events::try_recv`, retention policy and channel error types alone. Add redacted endpoint `Debug` only if needed beyond private derives; no keyed stream map in the runtime. |
| 7. Shutdown and permits | Native `Semaphore::acquire().await` already returns an owned permit: no outer `Arc`, clone or closed-error unwrap. Both arms preserve the two-channel server drain, join the purge task and drop the listener before waiting for handlers. `Runtime::shutdown_graceful` closes admission and drains the whole runtime; it is not a connection shutdown signal. The CLI must opt into Unix `signal`. | Keep the simpler semaphore. Document the distinction between peer notification, joining application work and stopping workers (and when `CancellationToken` and `WaitGroup` fit). No new shutdown API. |
| 8. Compatibility and blocking entry points | `ritsu-compat` supplies I/O traits, not ambient Tokio execution, time, signal or sockets. Those sites still move in the compat arm. The blocking client uses `LocalExecutor::run_until` instead of a current-thread Tokio runtime; its executor makes it thread-affine. | Document the shim's boundary and the distinction between the local and worker entry points. Do not emulate a Tokio driver or add a new blocking-client runtime mode here. |

## Reproduction and limits

```sh
cargo +stable test --locked --manifest-path examples/mini-redis/Cargo.toml
cargo +stable test --locked --manifest-path examples/mini-redis/Cargo.toml --features compat
```

[Checks](../.github/workflows/ci.yml) runs both on Linux, including doctests.
The port carries all 15 upstream non-doc cases (the unchanged TTL assertions
move to a unit-test fixture so `TestClock` need not be public) and 11 doctests.
Added tests cover server drain (idle and subscribed clients get EOF), a
16 KiB frame with trailing pipelined commands, blocking-client hostname
resolution, and key expiration before background cleanup. A GET checks any
stored deadline while holding the database lock; the purge task still reclaims
entries. Tests exercise loopback TCP and virtual TTL, not a real SIGINT
end to end. They are not proofs, a soak, a resource bound on RESP input or a
measurement of fairness or CPU cost. The application relies on the present
scheduler, OS sockets, time driver and the resolved ecosystem crates.

Trial misses: Cargo initially found the enclosing checkout's workspace despite
the root exclusion (101); an explicit standalone workspace fixed that. The
first native check found the non-`Sync` rejected future and unsupported `Debug`
derives (101). The next found that Ctrl-C is opt-in (101). Strict Clippy found
an inherited redundant iterator conversion and the test wrapper's no-op async
block in production (101); both were removed. Full-frame write staging was
not implemented: it would add a bulk copy and retain a larger per-connection
buffer than the upstream writer. The first Linux run passed both port jobs
but the repository dependency gate rejected the inherited lockfile (1); the
standalone lock was regenerated without changing gate policy. The port still
does not test Tokio's optional exporter, Windows, or the replacement task core.

## Follow-up

`SpawnErrorKind` now implements `Display` and `Error`, with the same text as
`SpawnError<F>`. Three port calls use `.map_err(|e| e.kind())?`; the future
is dropped at that boundary and the old `into_inner()` path still recovers
it when needed. The runtime test boxes the rejection of a `Send`, non-`Sync`
future and downcasts it to `Full`.

The native command-first loop failed the flood trial: two command replies
arrived before a queued publication. A trial that only wrote commands to TCP
was not a reliable control: the read can still be pending. The final test
queues 64 commands in the parser buffer and 64 publications in the active
subscription before polling the handler. With a fixed command-first order,
both arms returned two command replies (101); after giving the other input
first poll on each completed turn, both arms returned one of each (0). This
change does not preempt a frame write or bound wall time. The first Linux
run also exposed an ordering assumption in the port's `pub_sub` wire test:
`StreamMap` can deliver either of two ready channels first. The test now
observes the first delivery before publishing to the second channel. The
byte, subscriber-count and no-extra-delivery assertions are unchanged.

```sh
cargo +stable test --locked --manifest-path examples/mini-redis/Cargo.toml --lib publications_get_a_turn_under_a_command_flood
cargo +stable test --locked --manifest-path examples/mini-redis/Cargo.toml --features compat --lib publications_get_a_turn_under_a_command_flood
cargo +stable test --locked -p ritsu --test spawn rejected_non_sync_future_reports_a_boxed_kind
```
