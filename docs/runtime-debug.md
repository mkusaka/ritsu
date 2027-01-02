# Runtime debug profiler

```sh
out=$(mktemp -d)
RITSU_DEBUG="$out" cargo +stable run --locked -p ritsu-core-proto --features runtime-debug --example debug_http -- faults
cat "$out/request.report.txt"
```

```text
Task time (µs; total/max) — retained history; lost=0 skipped_rings=0 untracked=0 sampled_out=0 partial_tasks=0
debug_http.rs:69 tasks=1 polls=2 moves=0 run=420/380 ready=247/230 timer=161973/161973
debug_http.rs:89 tasks=1 polls=3 moves=1 run=637/368 ready=292/249 io_read=440/440 lock=161146/161146
debug_http.rs:92 tasks=1 polls=2 moves=1 run=50377/50352 ready=566/529 io_read=111482/111482
debug_http.rs:86 tasks=1 polls=3 moves=0 run=870/716 ready=128/117 io_read=81/81 timer=80922/80922
debug_http.rs:79 tasks=1 polls=1 moves=0 run=477/477 ready=73/73
debug_http.rs:119 tasks=1 polls=1 moves=0 run=160/160 ready=2/2
long poll: #5 debug_http.rs:92 CPU hog handler worker=2 at=3229 for=50352
long timer wait: #1 holds cache lock at debug_http.rs:72 time=2329 for=161973
long lock wait: #4 waits for cache at debug_http.rs:37 time=3197 for=161146 acquired_by=#1 debug_http.rs:69
long timer wait: #3 slow handler at debug_http.rs:35 time=3346 for=80922
```

The slow handler spent 81 ms awaiting a timer, the lock waiter spent 161 ms behind task 1, and the hog held a worker for one 50 ms poll. These are different fixes. Run the same command with `clean` and a fresh directory: all three replies still validate, with no long poll, scheduling delay or long wait reported in the local control. Durations and worker placement vary.

## Use it

Enable `runtime-debug` on the moving core. Set `RITSU_DEBUG` to an existing private directory (the first runtime writes on shutdown), or use three lines in `main` with a direct dependency on the unpublished, provisionally named `ritsu-debug` crate:

```rust
let _debug = ritsu_debug::session("./debug-out");
let runtime = ritsu_core_proto::runtime::Builder::new(2).build()?;
runtime.block_on(app());
```

Read `request.report.{txt,json}` first. The text prints up to eight spawn sites and the first three outliers of each kind; JSON keeps all retained groups. `request.timeline.json` has each segment and its termination reason. For text use `println!("{}", ritsu_debug::history(Filter::All))`; pass `Filter::Spawn("debug_http.rs", 92)` or `Filter::Name("CPU hog handler")` to select one site or name. Names come from `ritsu_debug::named("static label", future)`, scoped to poll and usable for a foreign await. `ritsu_debug::at(future)` adds a site without naming the task. Compile-time basenames are used to omit private absolute paths; same basename and line may need a unique manual label.

Open `request.trace.json` as a **local file** in [Perfetto](https://ui.perfetto.dev), not via a shared URL. Worker tracks show who ran; task tracks show colored running, ready and suspended slices, plus wake-to-poll arrows. Application spans appear in their enclosing poll. The real faulty and clean captures imported in the published **Perfetto v60.0** processor with networking denied: 134 slices / 6 flows and 70 slices / 5 flows respectively, with no reported import errors. The tracing example imported two application span slices and six app markers. This verifies the UI's local file format through its processor, not a browser session.

Use `debug::capture(dir)` from a control thread, including while a worker is blocked. A guard from `debug::automatic(dir, duration)` arms a one-shot deadline and installs a first-panic capture that chains the existing hook. `*.txt` and `*.json` without a `report` or `timeline` suffix are live task dumps. A poll still running at 20 ms is `blocked_poll`. Linux kernel stack symbols are opportunistic; user stacks and macOS worker stacks are not collected. Files use create-new and 0600 on Unix; a failed write can leave a partial set. No socket, upload or payload collection. An eventual live view would need a local authenticated endpoint, schema versioning, bounded subscriber backpressure, explicit field policies and separate perturbation tests; none ships here.

## What the times mean

- **Running** is inside a future poll. **Ready** is between initial submission or the effective wake and the next poll. A wake during a poll starts ready time only when that poll gives up the permit. **Suspended** is the rest, with the observed reason; these three sum to the task's observed pollable lifetime. Dropping/cancelling an idle task ends that interval; the time in a destructor is outside poll accounting. A stopped-clock test checks the sum, wake and move across two workers; a capture in progress ends the final visible interval at capture time.
- `sleep`, `Mutex::lock`, bounded `recv`, TCP `read`/`read_exact`/`accept`, and `Handle::join_at()` capture a constructor's caller. That is an await site when constructed inline, not necessarily where a pre-built future is later awaited. An `async fn` body, arbitrary `Waker` implementation or foreign future exposes no automatic await/call site. Use `at` or `named` at that boundary; an unobserved reason stays `unknown`. A select can leave several wait hints in the live dump; the timeline chooses the first concrete hint on that poll, not a dependency graph. Wakes show source task (when available), worker, cause, and annotated/internal delivery site, not a guessed stack. Real remaining timer time is sampled at dump; virtual remaining time at poll.
- The observer lives in `crates/ritsu-debug`; runtime sources hold only feature-gated hooks at spawn/wake/poll/retire, the one-line worker registration, and driver/primitive wait/delivery sites. The present worker core does not enumerate tasks; shared wait hooks and the stress harness root adapter remain available. Per-task sequence gaps break history instead of becoming fabricated waits. The bounds are 4,096 live slots, 4 wait hints per task, 128 worker rings plus the shared lane, and 1,024 entries per ring. Application records cap field copies at 8 × 128 bytes. Overwrite, untracked, sampled and skipped-ring counts are visible. A capture combines worker snapshots, not a stop-the-world state.
- Earlier controls reproduced the planted lost wake, lock and blocked poll. The historical WebSocket seed `10003283729034557508` completed 20 times in each build on macOS; that is not a diagnosis of the original hang. See [the original pilot record](progress.md#2027-01-02--debug-a-task-without-waiting-for-its-worker).

## Use `tracing`, not a second span API

[`Instrument`](https://docs.rs/tracing/0.1.45/tracing/trait.Instrument.html) enters on each poll and exits before suspension. Both Ritsu cores passed the poll/neighbor test; the moving-core test forces a migration while the first worker is blocked, checks cancellation enters the span while dropping the future, and detects a planted `Span::enter()` guard held across await. The report flags the guard's span and await location; the test also observes its incorrect context in the neighbor. Prefer `future.instrument(span)` over holding an entered guard in an async body.

`ritsu-debug-tracing::Timeline` is an independent `tracing_subscriber::Layer`; neither runtime depends on it. It records name, target, level and file/line. No field values unless explicitly opted in by field name (`Timeline::with_fields(&["request"])`); don't allow control-plane secrets or payload fields. This policy doesn't change what another layer, such as `fmt`, already prints. `emit_runtime(&history.report())` relays long polls, long scheduling delays and ended tasks through the caller's subscriber from a control thread, at most eight events per kind and one emission per second. The [`subscriber` example](../crates/ritsu-debug-tracing/examples/subscriber.rs) composes ordinary `fmt` and an exporter-style layer using the subscriber's standard span context; it counts exports in memory rather than opening a telemetry connection.

`cargo +1.95.0 check -p ritsu-debug-tracing --lib` passed. The release span microprobe (`cargo +stable run --release --locked -p ritsu-debug-tracing --example span_cost`) measures one span over two polls and drop, 200,000 spans after warmup on arm64 macOS. The initial sample measured 0.70 ns bare, 2.82 ns disabled (zero allocations), 106.57 ns enabled registry (6 allocation calls total), and 86.98 ns with the bridge enabled but no active recording (zero allocations). The duplicate measured 2.69 ns disabled, 105.50 ns enabled registry and 125.49 ns for the enabled idle bridge. With recording active, the bridge took **4.51–6.99 µs and six allocations per span** across two polls and drop. This is far above plain `tracing` (about +4.4 µs in the quieter paired sample), so full application recording stays opt-in, not a low-overhead blanket telemetry setting. These are microbenchmarks, not HTTP CPU results. Keep `tracing`: the disabled path remained allocation-free, the minimum compiler worked, and async context passed both cores.

## Prior art and qualification

| Reference | What to put on the first screen | Cost/local boundary |
| --- | --- | --- |
| [Go 1.25 goroutine analysis](https://github.com/golang/go/blob/go1.25.0/src/cmd/trace/goroutines.go) and [flight recorder](https://go.dev/blog/flight-recorder) | Separate execution, scheduler wait and blocking by cause, then jump to the affected goroutine | Requires runtime scheduling events and bounded recent history; trace CPU is workload-dependent |
| [tokio-console task histograms](https://github.com/tokio-rs/console/blob/main/console-api/proto/tasks.proto) | Poll duration and scheduling delay deserve independent extremes; averages conflate them | Tokio runtime tracing plus a subscriber; Ritsu uses totals/max and timestamped outliers, not histograms or a live service |
| [JFR and thread dumps, JDK 25](https://docs.oracle.com/en/java/javase/25/docs/specs/man/jcmd.html) | Start with the worst events in a rolling recording, then inspect their surrounding activity | Disabled recording does no event work; live collection costs depend on settings. Offline analysis stays off the target |

`bash scripts/same-code.sh 67e096bc proto` found **6,661 symbols and 268,161 normalized feature-off instruction lines identical** against the prior pilot at the same source path (official stable 1.101.0, arm64 macOS). The Linux recording gate is separately defined: three free GitHub-hosted hosts each on x86-64 and arm64; on each host run eight-peer 64-byte echo bursts and HTTP/1.1 keepalive bursts over the actual server parser. Alternate off/on/duplicate-off starts, validate the entire reply cohort, and compare median paired server CPU per reply with **1.05×** as the limit. Duplicate drift ≥5% or client CPU share ≥85% is inconclusive. Export is excluded from timed CPU. Measure the `RITSU_DEBUG_EVERY=10` fallback on the same hosts (first and every tenth task per spawn line; unrelated driver events omitted). Qualify full recording and the sampled profile separately. Do not report qualification until each workload has three valid hosts on each architecture. The previous one-Mac echo pilot at 0.964× is not Linux evidence for this implementation.

Dispatch the Linux screen with `gh workflow run baseline.yml --ref exp/runtime-debug -f runtime_debug=true`. Build two releases (`proto` and `proto-runtime-debug` in `perf/baseline`, or `debug_http` with/without `runtime-debug`) and pass them to `python3 perf/runtime_debug.py OFF ON --protocol echo` (or `--protocol http`) for a local pilot. Results from the hosted gate are paired CPU observations, not task protocol proofs.
