# Runtime debug profiler

**Recommended for diagnosis: `RITSU_DEBUG_EVERY=10`, `RITSU_DEBUG_LOCKS=0`.** Keep recording off when you need a reliable ≤5% CPU budget. Full task recording missed on both protocols and architectures. Sampling passed the first paced screen, but ARM64 HTTP missed in both later screens even with locks off (1.0511× and 1.0655× on two hosts in the repair rerun). Enable locks only for a targeted capture; neither lock profile has qualified.

### Paced Linux verdict at 1.05×

Each result is the range of **valid** paired recording/off CPU ratios, then hosts at or below 1.05× / valid hosts. A valid miss rejects the cell; if all valid hosts pass but there are fewer than three, the cell is inconclusive. Duplicate spreads are percentages for hosts 1/2/3. The first screen had 24/24 valid cells; the second had 46/48. Its one invalid host, ARM64 echo host 2 sampled, was invalid both with and without locks: 9.48% duplicate spread, with raw ratios 1.0243×/1.0415×. The repair rerun had 48/48 valid cells (peak client CPU 26.20%, peak late slots 0.03%). Across all three screens, the highest client CPU and late-slot shares were 28.40% and 0.17%; both were within the limits.

| Screen / workload | Full | 1 in 10 | Full + locks | 1 in 10 + locks | Duplicate spread: full; sampled (%) |
| --- | --- | --- | --- | --- | --- |
| [Task only][tasks-screen], x86-64 echo | 1.0298–1.0911, 1/3 | 1.0162–1.0402, 3/3 | — | — | 1.10/1.72/1.93; 0.55/1.72/3.94 |
| [Task only][tasks-screen], x86-64 HTTP | 1.0348–1.0782, 1/3 | 0.9938–1.0354, 3/3 | — | — | 0.72/2.73/2.80; 0.84/2.52/3.58 |
| [Task only][tasks-screen], ARM64 echo | 1.0604–1.0824, 0/3 | 1.0166–1.0305, 3/3 | — | — | 1.28/3.29/0.63; 1.98/1.93/0.57 |
| [Task only][tasks-screen], ARM64 HTTP | 1.0869–1.1138, 0/3 | 1.0212–1.0477, 3/3 | — | — | 1.09/1.97/0.48; 0.35/0.47/1.23 |
| [Lock-era][locks-screen], x86-64 echo | 1.0391–1.0979, 1/3 | 1.0255–1.0497, 3/3 | 1.0458–1.1097, 1/3 | 1.0183–1.0305, 3/3 | 2.38/2.54/1.43; 2.58/1.65/1.94 |
| [Lock-era][locks-screen], x86-64 HTTP | 1.0335–1.0959, 2/3 | 0.9617–1.0193, 3/3 | 1.0509–1.1714, 0/3 | 1.0174–1.0557, 2/3 | 2.01/0.69/0.56; 3.19/0.55/0.68 |
| [Lock-era][locks-screen], ARM64 echo | 1.0599–1.0801, 0/3 | 1.0098–1.0156, 2/2 | 1.0693–1.0933, 0/3 | 1.0123–1.0165, 2/2 | 1.08/1.26/2.28; 1.26/9.48/0.88 |
| [Lock-era][locks-screen], ARM64 HTTP | 1.0959–1.1099, 0/3 | 1.0405–1.0525, 2/3 | 1.1651–1.1777, 0/3 | 1.0518–1.0661, 0/3 | 0.73/1.15/0.91; 1.47/1.24/1.98 |
| [Repair rerun][repair-screen], x86-64 echo | 1.0312–1.0345, 3/3 | 1.0112–1.0261, 3/3 | 1.0325–1.0401, 3/3 | 1.0144–1.0287, 3/3 | 1.49/1.63/1.37; 1.08/0.72/1.55 |
| [Repair rerun][repair-screen], x86-64 HTTP | 1.0403–1.0515, 2/3 | 1.0120–1.0319, 3/3 | 1.0613–1.0860, 0/3 | 1.0148–1.0331, 3/3 | 0.41/0.78/1.85; 0.93/0.94/0.93 |
| [Repair rerun][repair-screen], ARM64 echo | 1.0386–1.0631, 1/3 | 1.0119–1.0176, 3/3 | 1.0463–1.0610, 1/3 | 1.0091–1.0251, 3/3 | 2.00/1.69/2.03; 1.58/2.30/1.27 |
| [Repair rerun][repair-screen], ARM64 HTTP | 1.0824–1.1236, 0/3 | 1.0290–1.0655, 1/3 | 1.1269–1.1531, 0/3 | 1.0341–1.0880, 1/3 | 1.87/1.23/1.85; 1.31/0.94/1.78 |

[tasks-screen]: https://github.com/mkusaka/ritsu/actions/runs/53306137001
[locks-screen]: https://github.com/mkusaka/ritsu/actions/runs/53316250077
[repair-screen]: https://github.com/mkusaka/ritsu/actions/runs/53324240996

The lock-era HTTP fixture adds one application mutex acquisition per reply to **every** arm; do not pool these HTTP results with the first screen. Within the second screen, locks added 2.2–6.7% over the full recorder on x86-64 HTTP and 5.2–7.3% on ARM64 HTTP. Echo has no injected application lock and its incremental full-lock price was 0.3–0.7% on x86-64 and 0.3–1.8% on ARM64. The gate compares each arm with feature-off, not the incremental ratio.

### Cost sites and one repair

- **Task recording:** release IR shows separate clock calls for [wake, poll entry and poll return](https://github.com/mkusaka/ritsu/blob/e9347325/crates/ritsu-debug/src/lib.rs#L491-L547) ([return clock](https://github.com/mkusaka/ritsu/blob/e9347325/crates/ritsu-debug/src/lib.rs#L655-L676)), plus driver stamps. Those timestamps distinguish running, ready and suspended time; merging them would change the measurement. The task slot is locked around the transition, and [`Recorder::event`](https://github.com/mkusaka/ritsu/blob/e9347325/crates/ritsu-debug/src/lib.rs#L410-L429) serializes the ring write, eviction and loss count. The shared free list is a spawn/retire cost, not a per-poll cost. These sites are unchanged by the repair.
- **Lock recording:** in the measured build the application tracker took the same shared mutex to stamp [a queued wait and a successful acquisition](https://github.com/mkusaka/ritsu/blob/e9347325/crates/ritsu-debug/src/locks.rs#L135-L221), [release a hold](https://github.com/mkusaka/ritsu/blob/e9347325/crates/ritsu-debug/src/locks.rs#L230-L247), and [check suspension](https://github.com/mkusaka/ritsu/blob/e9347325/crates/ritsu-debug/src/locks.rs#L288-L312), even when a pending task held no observed locks. The acquisition path also updates the site and live-hold indexes. Worker counters use separate lane storage, not this mutex.
- **Observed locally, not Linux attribution:** Samply 0.13.1 via `prof-assert run` on the pre-repair, locks-on macOS HTTP fixture validated 112,000 replies. Clock stacks included poll, wake and return; 96 worker samples included the recorder writer and 19 `__psynch_mutexwait` leaves included the suspension check. The capture had 0.05% unresolved leaves but no user/kernel split, no matched profile duplicate, and 2,404 late slots. It locates work and contention; it does not divide the Linux CPU delta by line.
- **Repair:** carry a task-local upper bound on outstanding observed holds across polls. A zero bound skips the shared application lookup on `Pending` and the empty nesting scan on acquisition. A release from another task or thread can leave the count conservatively high; the next pending poll reconciles it under the tracker. The repair changes no clock, ring, sampling or admission rule. No profile qualified across both protocols and architectures in the rerun. Sampled ARM64 HTTP passed only one of three hosts with or without locks; with locks it reached 1.0880×. Keep the recommendation above.

### Earlier saturated screen

[Screen 53299809911](https://github.com/mkusaka/ritsu/actions/runs/53299809911) found no valid pass or miss: every cell had a peak client CPU share of 99.93–100.00% against the <85% validity requirement. Below, each host is `recording/off CPU per reply; duplicate-off spread`; the last column counts ratios numerically above **1.05×**, not valid misses.

| Profile | Architecture / protocol | Host 1 | Host 2 | Host 3 | Above 1.05× |
| --- | --- | ---: | ---: | ---: | ---: |
| Full | x86-64 echo | 1.041; 1.16% | 1.038; 1.64% | 1.119; 2.07% | 1 |
| Full | x86-64 HTTP | 1.033; 1.98% | 1.031; 1.41% | 1.099; 1.29% | 1 |
| Full | ARM64 echo | 1.151; 2.25% | 1.116; 4.82% | 1.127; 4.83% | 3 |
| Full | ARM64 HTTP | 1.091; 1.30% | 1.082; 1.87% | 1.095; 1.41% | 3 |
| Every tenth | x86-64 echo | 1.010; 1.42% | 0.979; 3.98% | 1.022; 1.57% | 0 |
| Every tenth | x86-64 HTTP | 1.031; 2.10% | 1.016; 1.59% | 1.038; 1.22% | 0 |
| Every tenth | ARM64 echo | 1.090; 5.36% | 1.031; 2.95% | 1.043; 1.43% | 1 |
| Every tenth | ARM64 HTTP | 1.016; 0.54% | 1.015; 1.36% | 1.020; 0.89% | 0 |

ARM64 sampled echo host 1 also failed the <5% duplicate-spread check. The paced screens above give the client a real 2 ms slot for each eight-peer burst and refuse a host if at least 1% of slots run late. They measure paced burst cost, not the saturated closed loop. The 1.05×, client and duplicate bars are unchanged.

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

## Lock recording

Set `RITSU_DEBUG_LOCKS=1` **before** starting a `runtime-debug` session. It is separate from task recording and off by default. Use `request.report.txt` for the six rows with the most cumulative wait time and `request.report.json` for all rows, order observations and worker counts. The lock summary is process-wide even with a task filter.

```sh
cargo +stable test --locked -p ritsu-core-proto --features runtime-debug --test debug_locks -- --nocapture
```

Excerpt from the planted control (µs; `total/max`):

```text
Locks worth looking at (µs; omitted=0, open holds=0, skipped=false)
kind | created -> acquired | acquired/waited | wait total/max | hold total/max | observed holder | held across await
Semaphore | debug_locks.rs:46 -> debug_locks.rs:72 | 1/1 | 60372/60372 | 12/12 | #1 debug_locks.rs:56 | 0
RwLock | debug_locks.rs:45 -> debug_locks.rs:71 | 1/1 | 60354/60354 | 14/14 | #1 debug_locks.rs:55 | 0
Mutex | debug_locks.rs:43 -> debug_locks.rs:70 | 1/1 | 60335/60335 | 29/29 | #1 debug_locks.rs:54 | 0
Mutex | debug_locks.rs:43 -> debug_locks.rs:54 | 1/0 | 0/0 | 66235/66235 | - | 1 at debug_locks.rs:58
Mutex | debug_locks.rs:44 -> debug_locks.rs:66 | 1200/0 | 0/0 | 4264/73 | - | 0
lock order inversion: debug_locks.rs:88 -> debug_locks.rs:89 / debug_locks.rs:92 -> debug_locks.rs:93 (not a deadlock)
```

- **Application:** a row groups `Mutex`, `RwLock` or `Semaphore` by creation and acquisition line. Count successful acquisitions, including successful `try` and owned operations. Wait time runs from the first observed queue registration to successful acquisition and includes time waiting to be polled again. Budget deferrals, cancelled acquisitions and holds outside tracked tasks are not counted. The holder shown is one observed at the start of the longest wait (the earliest tracked holder if there were several), not necessarily the only blocker. Hold time counts completed holds; dropped guards can finish the measurement on another thread. An outstanding hold associated with a task when it returns `Pending` is reported with its first known await line. Use `debug::at` if the future does not provide a site. Transferring a guard can make its acquisition task differ from its current owner; polling a select can leave several await hints. Neither an inversion nor a holder observation proves a deadlock. No live cycle detector is included.
- **Bounds:** up to 4,096 site pairs, live holds and order pairs each. Look at at most 16 already-held acquisitions per order observation. `omitted` counts skipped observations at these limits; `open holds` excludes incomplete durations, and a best-effort capture can show `skipped=true` for a busy application tracker. The task report's sampling and untracked counts also apply. No lock data, permit values or addresses are exported.
- **Runtime:** run queue, timer store, registration (driver sources and readiness), task cell (the immediate-ended result slot; ordinary task cells use atomic rights, not a mutex), and lookout gate. Each registered worker lane has a single writer; the lookout has its own lane with zero polls. Each rate is per 1,000 actual worker task polls, including unsampled polls; no rate for a lane with none. Outside/wake threads without a lane are excluded. `contended` counts failed initial tries, `retries` counts their blocking fallback, and `parked` counts explicit condition-variable waits. The standard mutex does not say whether a blocking fallback actually slept or retried internally. A snapshot is not synchronized across workers.

In the burst trial, **26% fewer atomics per reply did not lower CPU**. Contention and sleeping cost time; an uncontended lock costs little by comparison. Use [costgate](../perf/costgate.py) for executed atomic counts, [IR debug](../scripts/ir-debug.py) for release call sites, and this report to find where tasks actually waited.

### Lock recording cost

The hosted screen pairs recorder-only and recorder+locks with the same feature-off and duplicate controls and keeps the **1.05×** bar for both. Echo prices runtime lock counting; the HTTP fixture also acquires one application mutex per reply. Local macOS arm64 release smokes (eight starts per arm, 200 paced bursts per start) measured the following; neither is Linux qualification:

| Protocol | Recorder/off | Recorder+locks/off | Locks/recorder | Duplicate spread | Peak late slots | Verdict |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Echo | 1.087× | 1.027× | 0.893× | 3.5% | 36.5% | Inconclusive |
| HTTP | 1.006× | 1.117× | 1.099× | 11.1% | 31.0% | Inconclusive |

Reproduce with `python3 perf/runtime_debug.py OFF ON --compare-locks --bursts 200 --protocol echo` (or `--protocol http`). The local client missed the late-slot gate; the HTTP duplicate also exceeded 5%. Neither the apparent echo saving nor the HTTP increase is a valid acceptance result. The later [valid hosted misses](#paced-linux-verdict-at-105) justify keeping the switch separate.

## What the times mean

- **Running** is inside a future poll. **Ready** is between initial submission or the effective wake and the next poll. A wake during a poll starts ready time only when that poll gives up the permit. **Suspended** is the rest, with the observed reason; these three sum to the task's observed pollable lifetime. Dropping/cancelling an idle task ends that interval; the time in a destructor is outside poll accounting. A stopped-clock test checks the sum, wake and move across two workers; a capture in progress ends the final visible interval at capture time.
- `sleep`, `Mutex::lock`, bounded `recv`, TCP `read`/`read_exact`/`accept`, and `Handle::join_at()` capture a constructor's caller. That is an await site when constructed inline, not necessarily where a pre-built future is later awaited. An `async fn` body, arbitrary `Waker` implementation or foreign future exposes no automatic await/call site. Use `at` or `named` at that boundary; an unobserved reason stays `unknown`. A select can leave several wait hints in the live dump; the timeline chooses the first concrete hint on that poll, not a dependency graph. Wakes show source task (when available), worker, cause, and annotated/internal delivery site, not a guessed stack. Real remaining timer time is sampled at dump; virtual remaining time at poll.
- The observer lives in `crates/ritsu-debug`; runtime sources hold only feature-gated hooks at spawn/wake/poll/retire, the one-line worker registration, and driver/primitive wait/delivery sites. The present worker core does not enumerate tasks; shared wait hooks and the stress harness root adapter remain available. Per-task sequence gaps break history instead of becoming fabricated waits. The bounds are 4,096 live slots, 4 wait hints per task, 128 worker rings plus the shared lane, and 1,024 entries per ring. Application records cap field copies at 8 × 128 bytes. Overwrite, untracked, sampled and skipped-ring counts are visible. A capture combines worker snapshots, not a stop-the-world state.
- Earlier controls reproduced the planted lost wake, lock and blocked poll. The historical WebSocket seed `10003283729034557508` completed 20 times in each build on macOS; that is not a diagnosis of the original hang. See [the original pilot record](progress.md#2027-01-02--debug-a-task-without-waiting-for-its-worker).

## Use `tracing`, not a second span API

[`Instrument`](https://docs.rs/tracing/0.1.45/tracing/trait.Instrument.html) enters on each poll and exits before suspension. Both Ritsu cores passed the poll/neighbor test; the moving-core test forces a migration while the first worker is blocked, checks cancellation enters the span while dropping the future, and detects a planted `Span::enter()` guard held across await. The report flags the guard's span and await location; the test also observes its incorrect context in the neighbor. Prefer `future.instrument(span)` over holding an entered guard in an async body.

`ritsu-debug-tracing::Timeline` is an independent `tracing_subscriber::Layer`; neither runtime depends on it. It records name, target, level and file/line. No field values unless explicitly opted in by field name (`Timeline::with_fields(&["request"])`); don't allow control-plane secrets or payload fields. This policy doesn't change what another layer, such as `fmt`, already prints. `emit_runtime(&history.report())` relays long polls, long scheduling delays and ended tasks through the caller's subscriber from a control thread, at most eight events per kind and one emission per second. The [`subscriber` example](../crates/ritsu-debug-tracing/examples/subscriber.rs) composes ordinary `fmt` and an exporter-style layer using the subscriber's standard span context; it counts exports in memory rather than opening a telemetry connection.

`cargo +1.95.0 check -p ritsu-debug-tracing --lib` passed. The release span microprobe (`cargo +stable run --release --locked -p ritsu-debug-tracing --example span_cost`) measures one span over two polls and drop, 200,000 spans after warmup on arm64 macOS. The initial sample measured 0.70 ns bare, 2.82 ns disabled (zero allocations), 106.57 ns enabled registry (6 allocation calls total), and 86.98 ns with the bridge enabled but no active recording (zero allocations). The duplicate measured 2.69 ns disabled, 105.50 ns enabled registry and 125.49 ns for the enabled idle bridge. The first active bridge took **4.51–6.99 µs and six allocations per span** across two polls and drop. The release IR probe (`ir-debug.py` from `exp/ir-debug`) found a 128-byte `Arc<Application>` allocation and copy at each boundary, plus refcount operations on retirement; metadata strings themselves were static references. The bridge now moves the record inline into the already bounded ring, skips span-extension access without an allowlist, and shortens metadata paths at export. The probe no longer finds the Arc allocation or its copy; the remaining allocation site is conditional on opt-in field values. The warmed probe asserts **zero allocations without fields**. Nine local release starts gave **0.81 µs median** (0.35–1.35 µs) across two polls and drop: faster, but not a repeatable pass of the 0.5 µs target. Clock reads, ring locking and per-boundary dispatch remain; the IR is not a timing attribution. The larger record is enabled only from the bridge, not by the runtime-only CPU screen. Keep `tracing` and keep application recording opt-in.

## Prior art and qualification

| Reference | What to put on the first screen | Cost/local boundary |
| --- | --- | --- |
| [Go 1.25 goroutine analysis](https://github.com/golang/go/blob/go1.25.0/src/cmd/trace/goroutines.go) and [flight recorder](https://go.dev/blog/flight-recorder) | Separate execution, scheduler wait and blocking by cause, then jump to the affected goroutine | Requires runtime scheduling events and bounded recent history; trace CPU is workload-dependent |
| [tokio-console task histograms](https://github.com/tokio-rs/console/blob/main/console-api/proto/tasks.proto) | Poll duration and scheduling delay deserve independent extremes; averages conflate them | Tokio runtime tracing plus a subscriber; Ritsu uses totals/max and timestamped outliers, not histograms or a live service |
| [JFR and thread dumps, JDK 25](https://docs.oracle.com/en/java/javase/25/docs/specs/man/jcmd.html) | Start with the worst events in a rolling recording, then inspect their surrounding activity | Disabled recording does no event work; live collection costs depend on settings. Offline analysis stays off the target |

`bash scripts/same-code.sh 67e096bc proto` found **6,661 symbols and 268,161 normalized feature-off instruction lines identical** against the prior pilot at the same source path (official stable 1.101.0, arm64 macOS). The Linux recording gate is separately defined: three free GitHub-hosted hosts each on x86-64 and arm64; on each host run eight-peer 64-byte echo bursts and HTTP/1.1 keepalive bursts over the actual server parser. Alternate off/on/duplicate-off starts, validate the entire reply cohort, and compare median paired server CPU per reply with **1.05×** as the limit. Duplicate drift ≥5%, client CPU share ≥85%, or ≥1% late slots makes a host inconclusive. A 2 ms slot is late if the replies take the whole slot or the pacing sleep loses another whole slot; the client never compresses later bursts to catch up. Export is excluded from timed CPU. Measure the `RITSU_DEBUG_EVERY=10` fallback on the same hosts (first and every tenth task per spawn line; unrelated driver events omitted). Qualify full recording and the sampled profile separately. Do not report qualification until each workload has three valid hosts on each architecture. The previous one-Mac echo pilot at 0.964× is not Linux evidence for this implementation.

Dispatch the Linux screen with `gh workflow run baseline.yml --ref exp/runtime-debug -f runtime_debug=true`. Build two releases (`proto` and `proto-runtime-debug` in `perf/baseline`, or `debug_http` with/without `runtime-debug`) and pass them to `python3 perf/runtime_debug.py OFF ON --protocol echo` (or `--protocol http`) for a local pilot. Results from the hosted gate are paired CPU observations, not task protocol proofs.

## First Checks repair

[Checks 53295832215](https://github.com/mkusaka/ritsu/actions/runs/53295832215) stopped in six jobs. The recorder extraction already removed the original runtime source and public-type scanner failures; the remaining boundaries were repaired without skipping a control or removing a proof row.

| Job | Why it stopped | Repair or local check |
| --- | --- | --- |
| `quick` | Six unreviewed direct-access gaps and stale checker-module counts. The later HTTP fixture also made two prototype suites depend on HTTP through a dev-dependency. | Review and add the eight current diagnostic gaps; the relocated crate leaves the five production counts unchanged. Update the exact selection tests to include the fixture's real dependencies. |
| `io-controls` | The mutex owner-note appeared between `poll_lock` and the unlock, breaking the `metered_observe` source cut. | Review the gated note in place, with the budget branch and unlock order still required. The channel proof/control driver passed. |
| `atomic-cuts` | Seven new relaxed debug accesses lacked inventory entries. Five moved out of the core; two are still in the mutex. | Review the two remaining accesses as diagnostic-only and run the reservation test under Miri with the feature on. Both herd architectures compiled 28 production and 28 control litmus inputs locally. |
| `genmc` | Its generated site suite calls the same atomic inventory check, after the earlier memory cases ran. | The same repair; 33 production/control source pairs generated locally. The local check did not run the native GenMC solver. |
| grouped proofs | `library-proofs` failed: readiness observer and FIFO exact cuts did not account for gated notes, scheduler delivery had a second gated path, and wake/pause passed through a recorder wrapper. | Review both scheduler delivery paths and explicit wake/pause forwarding, refresh the exact source cuts, and rerun the duty and gap-close proof/control drivers plus the observer and FIFO mutations. |
| `stable ohm` | `stable` rejected the public `Dump`, `Task` and `Turn` in the core type inventory; Ohm passed. | The separate debug crate owns all three types. The core type inventory passed unchanged. |

The two mutex atomics cannot grant admission or publish data to the next acquirer. The trace wrappers do not replace wake and pause transitions or move callbacks under the driver gate. Debug bookkeeping remains outside the runtime protocol proofs; the updated exact cuts check that the observation path is not used to decide the protocol.
