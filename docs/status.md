# Where the work stands

Updated 2027-01-03. The main baseline is `60c7d039` (evening, all 38 jobs
passed). The night and January 4 morning trains are candidates.
See the [roadmap](plan.md) for order and the [1.0 checklist](one-zero.md) for release gates.

## Landed on 2027-01-02

Main has the four API freeze changes and Mini-Redis port, the HTTP/2 and
WebSocket proof links and protocol cancellation checks, and the interrupted
HTTP/1.1 output guard. The evening train brought in finding-guard policy and
source lints, the Rust 1.95 floor, hosted Checks policy and ARM64 pilot rules,
and the HTTP/2 listener replay and proof-link repairs. The current core still
ships. See the dated [engineering log](progress.md) for receipts.

## The new task core

**No replacement has qualified.** `exp/replacement-candidate-3` (`37ec8bcf`)
is the unfrozen base; `exp/replacement-candidate-3-public` (`644b7078`)
rehearses the public switch. Review the burst and sleep changes separately
before selecting anything for the joint hash. Neither branch is a pass.

| Work | What remains |
| --- | --- |
| Burst CPU, round 3 | [`exp/tokio-burst-gap`](https://github.com/mkusaka/ritsu/blob/69101aef8b1832f6bcae900094d8da0b7644d47974d77b4adbb5007171d08ce0/docs/tokio-burst-gap.md#round-three-breaking-schedules-and-screen) trials a worker FIFO without a mutex and a borrowed task waker. The queue ownership proof and waker count model have stated assumptions; the FIFO still uses mutual exclusion and is not lock-free. The paired screen must show whether they close the ARM64 CPU gap without hurting singles or help. |
| Sleep floor, round 3 | [`exp/sleep-floor`](https://github.com/mkusaka/ritsu/blob/39c8cbef2429711bb0d1741866bdafaa7b23e7ef651dface215b51537fe67fae/docs/sleep-gate.md) uses timerfd for the self-wait comparison and repairs the audit's stale-deadline timer coverage bug. Reject post-fire grouping and grouping combined with worker affinity; affinity alone also lost tail latency. Review the alarm repair on its own. |
| Fresh connections on ARM64 | [`exp/stage2-attribution`](https://github.com/mkusaka/ritsu/blob/e827c0918882a54c2eb634a66fe6a26cf389c78639d8c9e3abb8a879934aa947/docs/fresh-spawn-trial.md#retimed-arm64-readout) traces who wakes the first poll. [Delaying TCP registration](https://github.com/mkusaka/ritsu/blob/e827c0918882a54c2eb634a66fe6a26cf389c78639d8c9e3abb8a879934aa947/docs/fresh-lifecycle.md#registration-trial-rejected) missed its screen, so eager adoption was restored. The matched worker-count comparison is next. |
| Protocol controls and compiler | The rehearsal recorded sound controls for **81 of 120** protocol cells; calibrate the other 39 without moving the limits. Use official stable **1.100.0** on both ARM64 arms, require matching executed helper modes, and report the current-stable confirmation separately. [Compiler qualification](task-core-swap-checks.md#run-order-and-commands) does not change the Rust 1.95 floor. |
| Exact-candidate gates | The [replacement checklist](task-core-swap-checks.md) still needs light-load CPU and tail, depth, public counts and contracts, native blocked I/O, shutdown proof, the independent security audit and the final soak. Paid runs wait for free screens. |

## In work

| Subject | Next step |
| --- | --- |
| HTTP/2 upload | [`perf/http2-upload`](https://github.com/mkusaka/ritsu/blob/36b4b857f976ed75a72353c28b630877315ae7d50ca3cbb159b15b7ab87589b4/docs/http2-repair.md) measures upload batching and idle TLS memory; the replay is not an adoption verdict. |
| HTTP/1.1 allocations | [`perf/h1-allocations`](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md) has local counts and diagnostics; use paired hosted measurements for a timing verdict. |
| Adaptive lookout and retained readiness | Run the [Linux holds](lookout-hold.md) with the proved look budget; the [retained-readiness trial](readiness-loop.md#result-of-the-screen) needs controls that agree before adoption. |
| Protocol and core proofs | The [proof roadmap](proof-roadmap.md) tracks suspended cancellation and wakes. For the core, native delivery, registration credits and shutdown links remain open; see the [assumption audit](proof-assumptions.md). |
| Native HTTP/2 | The train includes the public [measurement and attribution tools](http2-gate.md), not a passing adoption verdict. Run the dedicated gate on the exact [opt-in listener](one-server.md) and again on the replacement. Hyper through `ritsu-compat` remains the supported 1.0 client. |
| Handler-book CPU | The listener book exceeded the 1% per-cell rule (up to 2.4% on ARM64, 1.7% on x86-64 after retiming). Registration redesign is open in the book lane; merging the correctness repair does not accept the cost. |
| Release preparation | Validate the Rust 1.95 floor on the remaining targets and with fresh downstream resolution. Registry rights and helper delivery stay on the [release checklist](one-zero.md). |

## Integration trains

- Morning (`ec53df19`) contains the night train through `725e0d34`, including
  its [qualified fixed-clock cost limits](zero-cost-checks.md#fixed-clock-requalification).
  [Combined full Checks](https://github.com/mkusaka/ritsu/actions/runs/53299401193)
  is the landing run for that candidate; the noon additions are separate.
- Noon starts at `ec53df19` and adds advisory [native profile checks](prof-assert.md),
  [release symbol and source-range diagnosis](ir-debug.md) and the repaired
  [executed-helper receipt](rust-version.md#scope-supported-builds-and-the-ci-receipt).
  Its ARM64 comparison uses official Rust 1.100.0 on both revisions without
  changing the 1.101.0 limits. The IR lane's own Checks had quick and Linux
  memory-diagnostics failures. Noon keeps the corpus in quick and runs the
  process census without libtest; the Linux-target Miri replay passed.
  [Noon Checks](https://github.com/mkusaka/ritsu/actions/runs/53302572162)
  runs on `30b2aa37`.
- Afternoon adds socket-owned connection limits, opt-in runtime debugging,
  and the [bounded WebSocket flush](websocket-proof.md). The TLS ending test
  uses `TCP_NODELAY` without changing its deadlines. The runtime-debug build
  repairs preserve unambiguous HTTP/2 assertions and the ordinary timer size
  bound. The TLS borrowed-waker patch remains documentation-only.
  [Afternoon Checks](https://github.com/mkusaka/ritsu/actions/runs/53305729686)
  was dispatched at `e262820b`.
- Evening starts at `e262820b`, adds the listener's 1 MiB open-head limit,
  ALPN ordering and handler-book repair alongside socket-owned seats. It
  includes the paced recorder screen and only the direct-body trial's
  [rejection record](h1-direct-body.md). It takes the afternoon's faster WebSocket
  flush and qualified monitor and spawn costs. The hosted count screen isolated
  an extra HTTP/1.1 configuration byte charge; registration now selects at the
  listener call sites without a stored flag. Full Checks of the repaired train
  passed before landing at `60c7d039`.
- Night adds the bounded-reply repairs and elapsed WebSocket message timeout,
  the five advisory function budgets, and separately enabled lock recording.
  Handler-book redesign, HTTP/2 upload work, and HTTP/1 allocation work are
  excluded. [Full Checks](https://github.com/mkusaka/ritsu/actions/runs/53326668768)
  at `d2bf440e` failed the WebSocket counts and macOS lint deadline; land only
  the morning train with those repairs.
- January 4 morning starts at `d2bf440e`. Qualified instruction counts now warn
  above the recorded value and deny above 2%; all exact non-instruction gates
  remain. The Linux lock-price rerun was in progress at its single status read.
  The queue/idle/waker package is [rejected](tokio-burst-gap.md#serialized-retry-pilot);
  only its documentation is included. Two x86-64 code-generation instruction
  values were re-recorded; the demo logger waits for the actual write result.
  The landing gate is Linux counts followed by full Checks on the repaired head.

## Known problems

- [Held HTTP/2 streams](http2-api.md#held-streams-can-fill-the-servers-budget)
  can fill the server budget. [Connection age](accept-scope.md#what-is-bounded-today)
  does not end active exchanges, upgraded sessions or detached work.
- A handed-on WebSocket counts toward `max_connections` (default 1,024), so a
  server with more open sockets has to [raise it](coming-from-tokio.md#updating-an-earlier-ritsu).
- Inherited descriptors on macOS and forgotten waiter permits remain
  [audit limits](security-runtime.md). See the [design review](security-design.md)
  for other gaps.

## For the owner to decide

The [1.0 decision list](one-zero.md#decisions-only-the-owner-can-make) covers
release, limits and changed public behavior. HTTP/3 framing work is experimental;
[transport](feature-candidates.md) waits for the owner.
