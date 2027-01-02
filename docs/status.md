# Where the work stands

Updated 2027-01-02 at `4297a1fc`. Work below is open unless marked as landed.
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
| Protocol controls and compiler | The rehearsal recorded sound controls for **81 of 120** protocol cells; calibrate the other 39 without moving the limits. Use stable **1.100.0** on both arms for ARM64 qualifying runs because of the [1.101.0 outlined-atomic dispatch regression](rust-version.md#spawnjoin-attribution). Do not count compiler-attribution runs as qualification. This is not a change to the MSRV. |
| Exact-candidate gates | The [replacement checklist](task-core-swap-checks.md) still needs light-load CPU and tail, depth, public counts and contracts, native blocked I/O, shutdown proof, the independent security audit and the final soak. Paid runs wait for free screens. |

## In work

| Subject | Next step |
| --- | --- |
| HTTP/2 upload | [`perf/http2-upload`](https://github.com/mkusaka/ritsu/blob/36b4b857f976ed75a72353c28b630877315ae7d50ca3cbb159b15b7ab87589b4/docs/http2-repair.md) measures upload batching and idle TLS memory; the replay is not an adoption verdict. |
| HTTP/1.1 direct body | [`perf/h1-direct-body`](https://github.com/mkusaka/ritsu/blob/ea6b90a3dcdeb3b45ab300f7ed1b79ea8a1606e7e156a3d/docs/h1-direct-body.md#screen-fixed-before-dispatch) measures direct payload reads against the existing refill path. |
| HTTP/1.1 allocations | [`perf/h1-allocations`](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md) has local counts and diagnostics; use paired hosted measurements for a timing verdict. |
| Adaptive lookout and retained readiness | Run the [Linux holds](lookout-hold.md) with the proved look budget; the [retained-readiness trial](readiness-loop.md#result-of-the-screen) needs controls that agree before adoption. |
| Protocol and core proofs | The [proof roadmap](proof-roadmap.md) tracks suspended cancellation and wakes. For the core, native delivery, registration credits and shutdown links remain open; see the [assumption audit](proof-assumptions.md). |
| Native HTTP/2 | Run the [adoption gate](http2-design.md#is-it-worth-maintaining) on the exact [opt-in listener](one-server.md) and again on the replacement before stabilizing. |
| HTTP output guard | The [narrow preflight stays opt-in](defect-lints-recall.md#http-output-keep-the-preflight-rule-as-a-narrow-audit); a typed receipt still needs to account for prefix and flush. |
| Release preparation | Validate the Rust 1.95 floor on the remaining targets and with fresh downstream resolution. Registry rights and helper delivery stay on the [release checklist](one-zero.md). |

## Next landings

1. `integrate/2027-01-02-night` (`92242e46`): core-only protocols, memory
   assertions, ARM64 dispatch receipts and pinned instruction-count clocks.
2. `integrate/2027-01-03-morning` (`5c9b15f9`): follows the night train with
   typed finding guards, deterministic wake budgets and live-stream h2spec fixes.

These are candidates, not landings. Each train needs green full Checks at the
exact commit before main moves.

## Known problems

- [Held HTTP/2 streams](http2-api.md#held-streams-can-fill-the-servers-budget)
  can fill the server budget. [Connection age](accept-scope.md#what-is-bounded-today)
  does not end active exchanges, upgraded sessions or detached work.
- [WebSocket handoff](task-core-swap-checks.md#websocket-handoff-limit) leaves
  the HTTP connection limit; the proposed application permit is not in place.
- Inherited descriptors on macOS and forgotten waiter permits remain
  [audit limits](security-runtime.md). See the [design review](security-design.md)
  for other gaps.

## For the owner to decide

The [1.0 decision list](one-zero.md#decisions-only-the-owner-can-make) covers
release, limits and changed public behavior. HTTP/3 framing work is experimental;
[transport](feature-candidates.md) waits for the owner.
