# Where the work stands

Updated 2027-01-02. One page for what is open now. Finished work leaves this page: the reasons are in the
[decision log](decisions.md), the order in the [roadmap](plan.md), and the
[release evidence and owner decisions](one-zero.md) on the 1.0 checklist.

## The new task core

**The current runtime is still the default.** [Attempt 1](task-core-swap-checks.md#candidate-2-dispatch-record)
missed stage 1. No replacement has been selected. Diagnose the two light-load
misses before choosing another revision; ARM64 depth calibration is separate.

| [Replacement condition](task-core.md#conditions-for-replacing-the-present-core) | What remains |
| --- | --- |
| Light-load CPU and p99 | `a7e91fa6` missed ARM64 burst CPU (up to 1.126× present) and x86-64 64-connection single p99 (1.283× present). The [wake pilot](task-core-swap-checks.md#why-the-light-load-cells-missed) helped one reproducing x86-64 host but left the ARM64 cause open. |
| Depth, p99 and throughput | ARM64 depth had no verdict at `a7e91fa6`; controls qualified at one worker on `0e77171c`. Use the [calibration](task-core-swap-checks.md#arm64-depth-calibration) for the next free screen; 8/12-worker verification remains open. |
| Public counts and compatibility | The [public rehearsal](task-core-swap-checks.md#public-switch-counts-and-coverage) found seven count misses. Branch repairs recovered five size counts in the rehearsal; rerun the full matrix on the selected revision. Review changed placement and capacity behavior, preserve live tests and verify rollback. |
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
| Proofs of whole protocol machines | HTTP/1.1, HTTP/2 [frames](http2-frame-proof.md), [streams](http2-proof.md) and [output](http2-output-proof.md), HPACK, [WebSocket](websocket-proof.md), [TLS](tls-proof.md) and the [client](http-client-proof.md) have proofs of production code. Each page names what is open, mostly cancellation of suspended operations and wakes. | [Roadmap](proof-roadmap.md) |
| Proofs of the new core | [Queues, sleep and wake](core-park-proof.md) and [scopes](core-scopes-proof.md) are proved in part, with the open rest named there. The [timer proof](core-timers-proof.md#coverage-through-a-wait) covers concurrent registrations under sequential consistency. The [assumption audit](proof-assumptions.md) leaves native lock and wake delivery open, and the driver still owes a distinct credit per live or provisional registration. Also open: [whether to wake another searcher](core-skipped-wakes.md#open-the-muted-call-for-spare-work). A thread without a runtime now waits [in its own event queue](local-executor-new-core.md). The [second rehearsal](task-core-stage2.md#what-the-trial-showed) passed 1,403 of 1,442 tests on macOS, including both blocked-worker cases. For the ten capacity-wait failures the prototype now has a [first-in, first-out handoff](progress.md#capacity-handoff-during-waker-replacement), which passes ports of these cases; the third rehearsal also passed the public failed-waker regression, not an exact-candidate pass. The other 29 concern fixed-scheduler internals or contracts that change at migration. | [Roadmap](proof-roadmap.md) |
| Native HTTP/2 adoption | `ritsu-http` now exposes the opt-in `unstable-h2` listener. No negotiated ALPN means HTTP/1.1. The request-cost screen passed for its candidate, not the exact integrated listener. Run the adoption gate and repeat on the replacement before stabilizing. | [Listener](one-server.md), [gate](http2-design.md#is-it-worth-maintaining) |
| Release preparation | Rehearse the six archives in CI. Registry rights and helper delivery are open; pin README links when the tag is chosen. Validate the [Rust 1.95 floor](rust-version.md) on the remaining supported targets and with fresh downstream resolution before publishing. | [Conditions for 1.0](one-zero.md) |
| HTTP output guard | The [audit](defect-lints-recall.md#http-output-keep-the-preflight-rule-as-a-narrow-audit) stays opt-in. The trial of a typed receipt still needs to carry actual prefix and flush accounting. | [Guard inventory](finding-guards.md) |
| HTTP/3 as an experiment | [Framing, field rules](http3-proof.md) and [QPACK](qpack-proof.md) without a dynamic table exist with proofs behind `unstable-h3`. A transport waits for the owner's decision | [Comparison](proof-roadmap.md) |

## Known problems

| Problem | Effect | State |
| --- | --- | --- |
| About a hundred HTTP/2 connections of held streams fill the 512 MiB server budget | While handlers neither read nor answer, new connections and streams are refused for up to 300 s, again and again | Known limit, with [advice for operators](http2-api.md#held-streams-can-fill-the-servers-budget) |
| Connection age does not end active exchanges, upgraded sessions or detached work | HTTP/1.1 has phase limits but no whole-exchange deadline; opt-in HTTP/2 has phase limits and a separate 300 s stream deadline | [Header, body, idle and write limits, and what stays unbounded](accept-scope.md#what-is-bounded-today) |
| Handed-on WebSockets now count toward the HTTP connection limit | A server with more than 1,024 open sockets has to raise `max_connections`, or new clients wait in the backlog | Decided, with `Event::ConnectionLimit` and a [note for updating](coming-from-tokio.md#updating-an-earlier-ritsu). [What counts](fair-admission.md#a-limit-for-each-address) |
| Uses that need care, limits still to come | See the page | [Design review](security-design.md) |
| Inherited descriptors on macOS, permits of forgotten waiters | A child process can keep a socket. `mem::forget` on a waiting acquire loses its permit | Limits, see the [audit](security-runtime.md) |

## For the owner to decide

See the [1.0 decision list](one-zero.md#decisions-only-the-owner-can-make) for
promotion and release policy, and [feature candidates](feature-candidates.md)
for optional API additions and the separate post-HTTP/2 transport decision.

The [10 ms patrol trial](research-light-load.md#one-lookout-clock-for-sleeping-workers)
saved 29–31% CPU per reply on x64 at 5k singles but missed the blocked-worker p99
limit on both architectures. Four ARM64 scenarios need a three-host repeat;
the adaptive lookout above is the open attempt to keep the saving.
