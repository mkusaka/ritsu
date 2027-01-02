# Runtime debug profiler

```sh
out=$(mktemp -d)
cargo +stable run --locked -p ritsu-core-proto --features runtime-debug --example runtime_debug -- lock "$out"
cat "$out/deadline.txt"
```

```text
Ritsu: 2 live tasks, 0 untracked spawns, 0 skipped slots, 0 workers sharing overflow
task 1 runtime_debug.rs:47 waiting worker=1 polls=1 wakes=0 last_poll_us=30578 wait=channel
task 2 runtime_debug.rs:54 waiting worker=1 polls=1 wakes=0 last_poll_us=30174 wait=lock(acquired_by=1)
```

Task 2 cannot get the lock. Task 1 acquired it and is waiting on a channel without letting it go. Read `deadline.json` for the same fields, or use **Open trace file** in [Perfetto](https://ui.perfetto.dev) on `deadline.trace.json`. The viewer processes local files on the device; opening one is not sharing or uploading it.

## Put it in a program

- Build the **moving** core with `runtime-debug`, off by default. Call `ritsu_core_proto::debug::start()` before creating the runtime or spawning tasks. From a separate control thread call `debug::dump()` for text/JSON, `debug::write_trace(writer)` for just the ring, or `debug::capture(dir)` for all three files. An application can call these from its existing control path; the profiler opens no socket or endpoint.
- For automatic capture, hold the guard from `debug::automatic(dir, duration)` around the operation. Its watchdog can sample a worker that never returns from a poll. Dropping the guard disarms its one process-wide deadline; the first-panic hook stays installed and chains the previous hook. It writes only the debug schema, never the panic payload. Use an existing private directory. Files are created without overwrites (0600 on Unix); a failed write can leave a partial set. Use a fresh directory per run. This is not crash recovery after `abort`, `SIGKILL`, or process-wide resource failure.
- A poll over 20 ms still in progress is `blocked_poll`; a returned long poll has a `slow` end event. On Linux the dump tries `/proc/self/task/<tid>/stack` and retains at most 32 kernel **symbols**, never addresses. It may be denied, empty, or race with poll completion. This cut does not capture userspace or macOS worker stacks. An external sampler is a separate step; do not publish its raw output as a Ritsu artifact.
- The last wake is a source task ID (if known), recorder worker, and cause (e.g. timer, readiness, channel, join). Worker 0 is outside a registered worker or in its overflow lane. A wait is a hint from the last poll, not a dependency graph or a claim that an event is still registered. A select can leave several hints; a foreign future may leave none. A lock reports who acquired it, not who currently owns a guard that was transferred to another task. Test-clock remaining time is sampled on poll; real timers show remaining time at capture.
- The bounds are **4,096 live-task rows**, **4 wait hints/task**, **128 worker rings plus one shared lane**, and **1,024 entries/ring** (132,096 events maximum, under 7.1 MiB of event records at 56 bytes each, excluding metadata and export buffers). Drops, overwritten entries and omitted panic slots are visible; a retained waker keeps a key, not a registry row. Artifacts contain opaque IDs, compile-time file basenames/lines, fixed event names and timing, not payloads, fds, peer addresses or headers.
- [Existing counters](../crates/ritsu/src/diagnostics.rs) answer “how much polling/yielding?” and `instrument` observes named futures individually. The profiler adds “which task and why now?” It connects moving-core `Runtime` tasks (including pinned tasks and `block_on`); direct spawn and synchronous adapters propagate the call site. Async spawn adapters can identify their internal submission point. The old runtime and delegated local executor do not enumerate tasks. Shared primitives can still feed known waits; the stress harness uses that support with its own root-poll adapter.

**Integration cuts:** the one-line worker-loop hook is `debug::worker()` in `run_worker`; park is `debug::event(Event::Park)` in `Driver::wait` (and the separate root `block_on`), not in the park protocol. `Scratch::deliver_traced` labels readiness and due timer batches after collection/unlocking; lookout rescue calls the same helper after dropping its gate. Spawn, wake and poll cuts are in `task.rs`; no scheduling choice, user callback, or future poll is performed by an observer. The debug lock can span the callback-free task word transitions (wake/pause), not user code, so a racing wake cannot make a waiting row overwrite a queued one.

## What other tools answer

| Reference | Question answered | Off → on cost | Runtime support needed |
| --- | --- | --- | --- |
| [tokio-console](https://github.com/tokio-rs/console#enabling-tokio-instrumentation) | Which tasks spend time busy, idle or scheduled? Which resources do they use? | Compile without Tokio tracing for no event traffic → tracing, aggregation and streamed updates; workload-dependent | `tokio_unstable`, runtime tracing spans and a subscriber |
| [Tokio task dump](https://docs.rs/tokio/latest/tokio/runtime/dump/) | In which async futures is a task suspended? | No request on ordinary builds → special re-poll with backtrace collection; not a preemptive stack sample | Supported Linux targets, unstable taskdump feature, workers able to participate |
| [Go goroutine dump](https://pkg.go.dev/runtime#Stack) | What is each goroutine's state and stack now? | No dump work until requested → traceback traversal/formatting; all-goroutine snapshot can pause execution | Runtime goroutine registry and stack metadata |
| [Go execution trace](https://go.dev/blog/execution-traces-2024) | What scheduled, blocked or woke a goroutine, and when? | No trace stream → reported 1–2% CPU for many apps since Go 1.21, not a guarantee | Runtime scheduler/GC events and cheap stack capture |
| [Go flight recorder](https://go.dev/blog/flight-recorder) | What happened before the slow request was noticed? | No rolling trace until enabled → continuous tracing plus bounded recent history and a snapshot write | Go 1.25 `runtime/trace.FlightRecorder`, chunked execution events |
| [async-backtrace](https://docs.rs/async-backtrace/latest/async_backtrace/) | Which framed futures are on the async stack? | No macros/frames → track framed polls; dump traversal; optionally wait for running frames | Instrumented futures; not a scheduler or resource inventory |
| [Java `Thread.print` and JFR](https://docs.oracle.com/en/java/javase/25/docs/specs/man/jcmd.html) | Which thread is blocked or holding a monitor? What happened in the preceding recording? | Dumps pay at request; JFR disabled records nothing → dump cost grows with threads; JFR cost depends on event settings and buffering | JVM stack/monitor metadata, runtime events and JFR repository |
| [Chromium / Perfetto](https://github.com/google/perfetto/blob/main/docs/getting-started/other-formats.md#chrome-json-format) | How did activity overlap across threads and processes? | Disabled categories skip recording → enabled producers pay per event, buffer and export; offline viewing costs no target CPU | Timestamped producer events, per-thread tracks and a trace reader |

## What the experiment showed

| Case | Before, same fixture without the feature | With recording on |
| --- | --- | --- |
| Lost wake (`lost`) | Not finished at 150 ms | Task 1, line 26: waiting on a real oneshot after one poll, zero wakes. The fixture suppresses the delivery; the dump alone cannot prove a wake was owed. |
| Lock across await (`lock`) | Not finished at 150 ms | Task 2, line 54: lock acquired by task 1, line 47, now waiting on a channel. |
| 50 ms blocked poll (`block`) | Finished by 150 ms; no record of the blocked worker | Task 1, line 59: `blocked_poll` at 32,826 µs on worker 1, with a poll start and no end yet. Stack unavailable on the Mac pilot. |
| Panic (`panic`) | Standard panic handling | The first-panic files show task 1 still polling, with earlier wake/poll events; the planted payload is absent from all 3 files. |
| `questions_with_and_without_tls`, seed `10003283729034557508` | Original Linux Checks job `164963686594` exited 101 without naming a wait; the other lane reports 1,000 exact local passes | The exact seed completed 20/20 on this Mac both off and on (`RITSU_STRESS_TCP=0`, `RITSU_STRESS_IO=worker`). The dump was empty after completion; the trace retained root polls, wakes, parks and timers, and reported overwrites. No claim to have reproduced, diagnosed or fixed the original hang. That test's `chaos::block_on` uses one root for both protocol peers, not a runtime worker per peer. |

Replay the WebSocket case using an existing fresh directory:

```sh
RITSU_STRESS_SEED=10003283729034557508 RITSU_STRESS_REPEAT=20 \
RITSU_STRESS_TCP=0 RITSU_STRESS_IO=worker RITSU_STRESS_DEBUG_DIR="$out" \
cargo +stable test --locked -p ritsu-stress --features runtime-debug --test ws \
  questions_with_and_without_tls -- --exact
```

## Cost and evidence boundaries

Criteria fixed before running: compare a feature-off release echo server against parent `4297a1fc` at the same source path; for active recording compare server CPU per validated reply, with alternating starts and a duplicate off control. Target **≤1.05×** off. Missing replies, a saturated client or duplicate drift as large as the measured effect (at least 5%) make the CPU pilot inconclusive. Use several hosts before promoting; this is an opt-in diagnostic pilot, not a scheduler promotion result.

- `bash scripts/same-code.sh 4297a1fc proto`: **6,663 symbols and 268,160 normalized instruction lines identical** on official stable 1.101.0, arm64 macOS (M1 Pro). The present-core control (`same-code.sh` without `proto`) had 2,682 symbols and 157,295 identical instruction lines. This compares executable code, not debug locations or all possible monomorphizations.
- Build `perf/baseline`'s `server` in release with `--features proto` and `--features proto-runtime-debug`, copying the two binaries before rebuilding. `python3 perf/runtime_debug.py OFF ON` reuses the repository's validated echo exchange: 2 workers, 8 loopback clients, 64 B, 24,008 replies/start. The pilot includes process start/shutdown and keeps all burst rounds back-to-back. Paired ratios on the same Mac: **0.951, 1.043, 0.844, 0.977, 0.940, 1.024**; median **0.964×**, duplicate drift 2.8%, max client share 22.1%. The target held on this host; do not infer a speedup or generalize to Linux or the production burst schedule.
- Tests exercise slot recycling with a stale notifier, bounded rings, the timer/join wait and wake sources, and the planted captures. Python parsed the emitted JSON and checked Chrome event phases and payload exclusion. These are executable observations, not proofs of scheduler fairness or hang detection. Use `prof-assert` for time by function, and the burst-gap poll/atomic probes for a controlled scheduling or operation-count question; the flight recorder instead preserves the events immediately before a symptom.
