# Where the work stands

Updated 2027-01-02. One page for what is open now. Finished work leaves this page: the reasons are in the
[decision log](decisions.md), the order of the work in the [roadmap](plan.md), the evidence on the linked pages.

## The new task core

**The current runtime is still the default.** [Attempt 1](task-core-swap-checks.md#candidate-2-dispatch-record)
missed stage 1. No replacement has been selected. Diagnose the two light-load
misses before choosing another revision; ARM64 depth calibration is separate.

| [Replacement condition](task-core.md#conditions-for-replacing-the-present-core) | What remains |
| --- | --- |
| Light-load CPU and p99 | `a7e91fa6` missed ARM64 burst CPU (up to 1.126× present) and x86-64 64-connection single p99 (1.283× present). The [wake pilot](task-core-swap-checks.md#why-the-light-load-cells-missed) helped one reproducing x86-64 host but left the ARM64 cause open. |
| Depth, p99 and throughput | ARM64 depth had no verdict at `a7e91fa6`; controls qualified at one worker on `0e77171c`. Use the [calibration](task-core-swap-checks.md#arm64-depth-calibration) for the next free screen; 8/12-worker verification remains open. |
| Public counts and compatibility | Recheck [seven count misses and proposed repairs](task-core-swap-checks.md#public-switch-counts-and-coverage) from the public rehearsal. Review indexed placement behavior with the owner, retain live coverage before deleting fixed paths, and verify rollback on the replacement. |
| Sockets and timers within 20 ms when all workers block | The [prototype met this condition](task-core-blocked.md#small-form-screen-2026-12-30-before-measurement); recheck on the replacement candidate. |
| Shutdown proof and long soak | The [proof](task-core-shutdown.md) found that a successful shutdown could leave a future to another thread, now fixed. That a sealed worker [drains and wakes every closer](core-delivery.md) is proved if tasks retire and callbacks run. Links to the runtime are tested, not proved. The [earlier soak](core-soak.md) used a different version. |
| [Security at rehearsal](task-core-stage2.md#security-at-rehearsal) | [Prototype audit and survivor evidence](security-runtime.md#rows-checked-again-on-the-new-core) at `bd583d05` and `25ac8038` do not clear the public gate. Recheck shipped limits, lifetimes, native delivery and Miri on the replacement. |

The [alarm wait trial](task-core-swap-checks.md#local-alarm-attendance-in-the-next-trial)
needs native counts, held help and a production-to-model link. A [stage 2 rehearsal](task-core-swap-checks.md#stage-2-rehearsal-passes-nothing)
cannot pass a gate. Paid work waits for the free screen; the long soak waits for the final public hash.
Twelve [further checks](task-core-swap-checks.md) stand beside these conditions.
Rerun the adjusted overload check on x64 and ARM. With two workers on one CPU
the prototype [missed the p99 limit](task-core-swap-checks.md#later-screen-and-fixture-evidence) on the one valid host.
See the [next experiments](task-core-shards.md#next-experiments) and [roadmap](plan.md#planned-and-not-started).

## In work

| Subject | Question | Where |
| --- | --- | --- |
| Adaptive lookout | An opt-in clock looks each 1 ms for a chosen number of quiet looks before it returns to 10 ms. Its [look budget](lookout-budget.md) is proved, and the holds 8, 16 and 100 wait for [Linux runs](lookout-hold.md). Before that budget it [missed the limit for stalls in series](research-light-load.md#preliminary-arm64-adaptive-screen) on two ARM hosts. With this clock a stall right after a rest below 9 ms can still be served later than 20 ms. The default clock is unchanged. | [Trial](adaptive-lookout.md) |
| Retained native readiness | The [paired Linux screen](readiness-loop.md#result-of-the-screen) was inconclusive on both architectures. The trial is not adopted and stays opt-in, which does not refute it. A new decision needs a measurement whose controls agree. First answer why paced HTTP on ARM loses p99. | [Readiness proof](readiness-loop.md#retaining-a-miss-across-enrollment) |
| Proofs of whole protocol machines | HTTP/1.1, HTTP/2 [frames](http2-frame-proof.md), [streams](http2-proof.md) and [output](http2-output-proof.md), HPACK, [WebSocket](websocket-proof.md), [TLS](tls-proof.md) and the [client](http-client-proof.md) have proofs of production code. Each page names what is open, mostly cancellation of suspended operations and wakes. The client drops credentials on a change of origin for good, also proved | [Roadmap](proof-roadmap.md) |
| Proofs of the new core | [Queues, sleep and wake](core-park-proof.md) and [scopes](core-scopes-proof.md) are proved in part, with the open rest named there. The [timer proof](core-timers-proof.md#coverage-through-a-wait) covers concurrent registrations under sequential consistency. The [assumption audit](proof-assumptions.md) leaves native lock and wake delivery open, and the driver still owes a distinct credit per live or provisional registration. Also open: [whether to wake another searcher](core-skipped-wakes.md#open-the-muted-call-for-spare-work). A thread without a runtime now waits [in its own event queue](local-executor-new-core.md). The [second rehearsal](task-core-stage2.md#what-the-trial-showed) passed 1,403 of 1,442 tests on macOS, including both blocked-worker cases. For the ten capacity-wait failures the prototype now has a [first-in, first-out handoff](progress.md#capacity-handoff-during-waker-replacement), which passes ports of these cases; the third rehearsal also passed the public failed-waker regression, not an exact-candidate pass. The other 29 concern fixed-scheduler internals or contracts that change at migration. | [Roadmap](proof-roadmap.md) |
| HTTP/1.1 and HTTP/2 request cost | The exact HTTP/1.1 landing tip passed 36 cells. The HTTP/2 candidate passed 30 cells; its landing merge and the combined branch were not timed. Round 28 integrated both with the stream count checks. HTTP/2 is still behind `unstable-h2` in the protocol crate and private in `ritsu-http`; integration of the redesign is not approval to expose it. | [Screen verdicts](http2-measure.md#final-paired-screen-verdicts), [HTTP/2 contract](http2-api.md) |
| WebSocket echo cost | Integration accepted after the repaired candidate passed all 15 cells under unchanged rules. The earlier miss still stands; its cause is unknown. | [Screen and limits](websocket-cost.md#passing-screen-and-integration) |
| Release preparation | Publication and minimum supported Rust policy are still open. | [Conditions for 1.0](one-zero.md) |
| HTTP/3 as an experiment | [Framing, field rules](http3-proof.md) and [QPACK](qpack-proof.md) without a dynamic table exist with proofs behind `unstable-h3`. A transport waits for the owner's decision | [Comparison](proof-roadmap.md) |
| Looking outside | Scheduler, HTTP/2 output, limits for each connection, I/O and ways to prove, against other systems and papers, each with a prototype | [Scheduler](research-scheduler.md), [HTTP/2 output](research-http2.md), [limits for each connection](research-isolation.md), [I/O](research-io.md), [ways to prove](research-verification.md) |

## Known problems

| Problem | Effect | State |
| --- | --- | --- |
| Unread HTTP/2 bodies can exhaust the shared receive window | Siblings are cancelled after 30 s behind unread whole uploads, or stall until unfinished holders are | Open. The larger grant was proved and [did not pass its gate](http2-window-sharing.md#gate-result) |
| About a hundred HTTP/2 connections of held streams fill the 512 MiB server budget | While handlers neither read nor answer, new connections and streams are refused for up to 300 s, again and again | Open, [what is refused](http2-window-sharing.md#when-the-server-budget-is-full) |
| Connection age does not end active exchanges, upgraded sessions or detached work | HTTP/1.1 has phase limits but no whole-exchange deadline; private HTTP/2 has phase limits and a separate 300 s stream deadline | [Header, body, idle and write limits, and what stays unbounded](accept-scope.md#what-is-bounded-today) |
| WebSockets leave the HTTP connection limit | After the handoff the HTTP server no longer counts them. A test holds five at a limit of two | Open. The proposal is a [permit of the application](task-core-swap-checks.md#websocket-handoff-limit) that moves with the socket |
| Uses that need care, limits still to come | See the page | [Design review](security-design.md) |
| Inherited descriptors on macOS, permits of forgotten waiters | A child process can keep a socket. `mem::forget` on a waiting acquire loses its permit | Limits, see the [audit](security-runtime.md) |

## For the owner to decide

- Six [first-program API choices](api-review.md#five-first-programs-ranked-proposals), especially file write names and timeout phases before 1.0.
- Whether to run the [HTTP/2 grant gate](http2-window-sharing.md#gate-result) again with more hosts. It missed on x86-64 under the fixed rule without showing a slowdown, so 1 MiB stays.
- ALPN `http/1.1` by default for HTTP servers in `ritsu-tls`, and optional limits for connections per address and for the total time of a client request in `ritsu-http`. See the [audit](security-protocols.md).
- Whether to pursue [10 ms instead of 1 ms patrols](research-light-load.md#one-lookout-clock-for-sleeping-workers). The trial saved 29–31% CPU per reply on x64 at 5k singles but missed the blocked-worker p99 limit on both architectures. Four ARM64 scenarios need a three-host repeat. The [adaptive lookout](adaptive-lookout.md) is the open attempt to keep the saving.
- What to do if only the second [replacement condition](task-core.md#conditions-for-replacing-the-present-core) is missed. If all pass, with the blocking [replacement checks](task-core-swap-checks.md) and approval of changed contracts and defaults, the replacement is already authorized.
- HTTP/2, see the [questions](http2-design.md#questions-for-the-owner): a common request type beside `Exchange`, the budgets by default, and what has to be gained.
- Whether to expose tenant keys and budgets in `ritsu-http`, and what to reserve before authentication. See [fair admission](fair-admission.md).
- A filter for resolved addresses on `TcpConnector`, and whether `LocalExecutor` contains the panic of a task. See the [design review](security-design.md#what-a-program-has-to-do-itself).
- HTTP/3 on Quinn with a layer of our own that is proved, as the [roadmap](proof-roadmap.md) proposes.
