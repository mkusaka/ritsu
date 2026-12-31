# Where the work stands

Updated 2026-12-31. One page for what is open now. Finished work leaves this page: the reasons are in the
[decision log](decisions.md), the order of the work in the [roadmap](plan.md), the evidence on the linked pages.

## The new task core

**Keep the current runtime.** The [per-worker queue experiment](task-core-shards.md)
missed the small-load CPU target. The early two-worker trial looked promising,
but the controlled runs could not settle p99 at 1,000 busy connections.

| [Replacement condition](task-core.md#conditions-for-replacing-the-present-core) | What remains |
| --- | --- |
| CPU/reply under light load | The new core uses more CPU than the present one. Resting sooner and fewer locks were not enough. The regular looks at the workers are the cost: without them serial CPU/reply was 0.72 of the experimental base on x64 and 0.85 on ARM, where Tokio had 0.71 and 0.84 ([curve](https://github.com/mkusaka/ritsu/blob/exp/direct-handoff/docs/price-of-help.md), measured before a fix, so only a direction). A [trial](https://github.com/mkusaka/ritsu/blob/exp/direct-handoff-2/docs/direct-handoff.md#confirmation-at-3c8925d2) that polls a ready task without the queue saved about 10% on x64 in the [longer repeat](research-light-load.md#result-of-the-repeat) but stayed 4% above Tokio at 64 connections. The ARM run was too noisy to judge. Most of the rest on x64 pays for the help to blocked workers, which Tokio does not give. |
| p99 and throughput with 8 and 12 workers | Check client capacity at 16 KiB. Defer the paid run until the CPU gap has a credible remedy. A [replay](busy-tail.md) of the busy p99 refused two more designs. It names a sufficient cause in a model, not the measured one. |
| Sockets and timers within 20 ms when all workers block | A [thread that serves them](task-core-blocked.md#small-form-screen-2026-12-30-before-measurement) is in the prototype, with proofs of its gate, and the two tests that a [rehearsal](https://github.com/mkusaka/ritsu/tree/rehearsal/new-core) failed for this reason now have passing counterparts. After one excess that did not repeat, its cost is within the limits on x64 and ARM. **Met in the prototype** |
| Shutdown proof and long soak | The [proof](task-core-shutdown.md) found that a successful shutdown could leave a future to another thread, now fixed. That a sealed worker [drains and wakes every closer](core-delivery.md) is proved if tasks retire and callbacks run. Links to the runtime are tested, not proved. The [earlier soak](core-soak.md) used a different version. |
| [Security at rehearsal](task-core-stage2.md#security-at-rehearsal) | Every cited test has a counterpart or a [named way to run it](audit-rehearsal.md). [Resource tests](audit-rehearsal.md#resource-bounds-and-shutdown) pass on the prototype. Check the default connection limits at accept and rerun the audit on the replacement |

A candidate is frozen at [`48a3162f`](https://github.com/mkusaka/ritsu/tree/exp/replacement-candidate). Its smoke jobs and the long soak
are started. The screens follow if they pass, and paid runs wait for the screens.
Twelve [further checks](task-core-swap-checks.md) stand beside these conditions. None has a result on a replacement yet.
The protocol, connection memory and overload checks now have jobs to run. The overload check no longer counts [pages that glibc keeps](task-core-swap-checks.md#allocator-pages-in-the-overload-check) and has to run again on x64 and ARM. With two workers on one CPU
the prototype [misses the p99 limit](task-core-swap-checks.md#later-screen-and-fixture-evidence) on the one valid host. The [cost map](cost-map.md) shows where the prototype spends more under light load.
See the [next experiments](task-core-shards.md#next-experiments) and [roadmap](plan.md#planned-and-not-started).

## In work

| Subject | Question | Where |
| --- | --- | --- |
| Adaptive lookout | An opt-in clock looks each 1 ms for a chosen number of quiet looks before it returns to 10 ms. Its [look budget](lookout-budget.md) is proved, and the holds 8, 16 and 100 wait for [Linux runs](lookout-hold.md). Before that budget it [missed the limit for stalls in series](research-light-load.md#preliminary-arm64-adaptive-screen) on two ARM hosts. With this clock a stall right after a rest below 9 ms can still be served later than 20 ms. The default clock is unchanged. | [Trial](adaptive-lookout.md) |
| Credits returned to the new core | A carry could mark a full stock as stopped. The [guarded credit](core-park-proof.md#stock-and-line-obligations-before-the-weak-memory-check) removes it, with one load and a strong CAS instead of an addition, and takes the room lock when the update is contested. Its cost is not measured. | [Decision 0395](decisions.md) |
| Retained native readiness | The [paired Linux screen](readiness-loop.md#result-of-the-screen) was inconclusive on both architectures. The trial is not adopted and stays opt-in, which does not refute it. A new decision needs a measurement whose controls agree. First answer why paced HTTP on ARM loses p99. | [Readiness proof](readiness-loop.md#retaining-a-miss-across-enrollment) |
| Proofs of whole protocol machines | HTTP/1.1, HTTP/2 [frames](http2-frame-proof.md), [streams](http2-proof.md) and [output](http2-output-proof.md), HPACK, [WebSocket](websocket-proof.md), [TLS](tls-proof.md) and the [client](http-client-proof.md) have proofs of production code. Each page names what is open, mostly cancellation of suspended operations and wakes. The client drops credentials on a change of origin for good, also proved | [Roadmap](proof-roadmap.md) |
| Proofs of the new core | [Queues, sleep and wake](core-park-proof.md) and [scopes](core-scopes-proof.md) are proved in part, with the open rest named there. The [timer proof](core-timers-proof.md#coverage-through-a-wait) covers concurrent registrations under sequential consistency. The [assumption audit](proof-assumptions.md) leaves native lock and wake delivery open, and the driver still owes a distinct credit per live or provisional registration. Also open: [whether to wake another searcher](core-skipped-wakes.md#open-the-muted-call-for-spare-work). A thread without a runtime now waits [in its own event queue](local-executor-new-core.md). The [second rehearsal](task-core-stage2.md#what-the-trial-showed) passed 1,403 of 1,442 tests on macOS, including both blocked-worker cases. For the ten capacity-wait failures the prototype now has a [first-in, first-out handoff](progress.md#capacity-handoff-during-waker-replacement), which passes ports of these cases but no rehearsal yet. The other 29 concern fixed-scheduler internals or contracts that change at migration. | [Roadmap](proof-roadmap.md) |
| HTTP/2 server | Complete enough to judge, still behind `unstable-h2` in the protocol crate and private in `ritsu-http`. The failure of h2spec `http2/6.3/2` was a race of the case and is now checked on the wire, and Miri runs the driver. The driver is polled three times for one small reply instead of six, which saved [at most a few percent](http2-measure.md#driver-turns-measured). Two DATA frames now travel in one write, and a download of 1 MiB costs [less than with hyper](http2-measure.md#warm-download-replay). Small replies and uploads are next. [Unread bodies can exhaust the shared window](http2-window-sharing.md); independent stream progress remains open. Over TLS, [each ALPN pair, stalled peers and close](tls-proof.md#loopback-release-checks) are tested with both protocols | [Contract](http2-api.md), [measurements](http2-measure.md) |
| CPU per request | Paired screens for [HTTP/1.1](../.github/workflows/http1-cost.yml), [HTTP/2](../.github/workflows/http2-cost.yml) and [WebSocket](../.github/workflows/websocket-cost.yml) can start from their branches, which hold the changes to judge. The fixture for HTTP/1.1 is on main, the other two are on the branches. The HTTP/1.1 screen is started. No change to the servers is on main yet | [Measurement policy](ci.md) |
| Release preparation | Six user crates list both licences and a README, which a check enforces. Rust 1.95 is the lowest compiler that builds them. An informational job compares the API with main. Nothing is published | [Conditions for 1.0](one-zero.md) |
| HTTP/3 as an experiment | [Framing, field rules](http3-proof.md) and [QPACK](qpack-proof.md) without a dynamic table exist with proofs behind `unstable-h3`. A transport waits for the owner's decision | [Comparison](proof-roadmap.md) |
| Looking outside | Scheduler, HTTP/2 output, limits for each connection, I/O and ways to prove, against other systems and papers, each with a prototype | [Scheduler](research-scheduler.md), [HTTP/2 output](research-http2.md), [limits for each connection](research-isolation.md), [I/O](research-io.md), [ways to prove](research-verification.md) |

## Known problems

| Problem | Effect | State |
| --- | --- | --- |
| HTTP/2 uses more CPU than hyper on Tokio for one request at a time | Medians on x64 and ARM without TLS: 12% and 3% more for serial small replies, 21% and 12% for an upload of 1 MiB ([screen](http2-measure.md#warm-download-replay)). A download of 1 MiB uses 19% and 11% less. On ARM most of the serial gap is the runtime, not HTTP/2. With bursts of 100 small replies it uses less, about 15% on x64 and 25% on ARM, but by the rules that is no proven win ([screen](http2-measure.md#paced-100-stream-results)) | Private until the owner decides |
| Small masked WebSocket messages cost more than before the proof | About 10% more CPU at 125 bytes and 3% at 4 KiB on x64, none at 1 MiB ([measurement](http-framing.md#mask-and-chunk-follow-up-obligations)) | Accepted, below 10 ns for each message |
| Small TLS exchanges cost more than before the proof | 4% to 9% more CPU at 125 bytes on four x64 hosts, without any system call in the count. 16 KiB and 1 MiB pass ([measurement](tls-proof.md#small-exchange-timing)) | Accepted. Revisit with a profile of a service with such small exchanges |
| A hostile HTTP/2 client can keep its connection for ever | Each stream ends after 300 s, but a new one can follow, because HTTP/2 connections have no greatest age | Open, and a [condition before the driver becomes public](overload.md#how-long-a-connection-keeps-its-seat) |
| WebSockets leave the HTTP connection limit | After the handoff the HTTP server no longer counts them. A test holds five at a limit of two | Open. The proposal is a [permit of the application](task-core-swap-checks.md#websocket-handoff-limit) that moves with the socket |
| Uses that need care, limits still to come | See the page | [Design review](security-design.md) |
| Inherited descriptors on macOS, permits of forgotten waiters | A child process can keep a socket. `mem::forget` on a waiting acquire loses its permit | Limits, see the [audit](security-runtime.md) |

## For the owner to decide

- Whether an eventual [capacity handoff](task-core-stage2.md#owner-decision-capacity-handoff) should count an assigned but unclaimed seat as `Full`.
- Six [first-program API choices](api-review.md#five-first-programs-ranked-proposals), especially file write names and timeout phases before 1.0.
- Whether [accepted connections](task-core-stage2.md#connection-ownership-at-accept) should own detached work and impose a 900-second lifetime.
- Whether to trade up to 5,504,924 extra bytes per connection for [HTTP/2 receive progress](http2-window-sharing.md) beside unread bodies. Keep 1 MiB for now.
- ALPN `http/1.1` by default for HTTP servers in `ritsu-tls`, and optional limits for connections per address and for the total time of a client request in `ritsu-http`. See the [audit](security-protocols.md).
- Whether to pursue [10 ms instead of 1 ms patrols](research-light-load.md#one-lookout-clock-for-sleeping-workers). The trial saved 29–31% CPU per reply on x64 at 5k singles but missed the blocked-worker p99 limit on both architectures. Four ARM64 scenarios need a three-host repeat. The [adaptive lookout](adaptive-lookout.md) is the open attempt to keep the saving.
- What to do if only the second [replacement condition](task-core.md#conditions-for-replacing-the-present-core) is missed. If all pass, with the blocking [replacement checks](task-core-swap-checks.md) and approval of changed contracts and defaults, the replacement is already authorized.
- HTTP/2, see the [questions](http2-design.md#questions-for-the-owner): a common request type beside `Exchange`, the budgets by default, and what has to be gained.
- Whether to expose tenant keys and budgets in `ritsu-http`, and what to reserve before authentication. See [fair admission](fair-admission.md).
- A filter for resolved addresses on `TcpConnector`, and whether `LocalExecutor` contains the panic of a task. See the [design review](security-design.md#what-a-program-has-to-do-itself).
- HTTP/3 on Quinn with a layer of our own that is proved, as the [roadmap](proof-roadmap.md) proposes.
