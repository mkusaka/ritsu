# Where the work stands

Updated 2026-12-30, 04:00 JST. One page for what is open now. Finished work leaves this page: the reasons are in the
[decision log](decisions.md), the order of the work in the [roadmap](plan.md), the evidence on the linked pages.

## The new task core

**Keep the current runtime.** The [per-worker queue experiment](task-core-shards.md)
missed the small-load CPU target. The early two-worker trial looked promising,
but the controlled runs could not settle p99 at 1,000 busy connections.

| [Replacement condition](task-core.md#conditions-for-replacing-the-present-core) | What remains |
| --- | --- |
| CPU/reply under light load | The new core uses more CPU than the present one. Resting sooner and fewer locks were not enough. A [price curve](https://github.com/mkusaka/ritsu/blob/exp/price-of-help/docs/price-of-help.md) shows what help within about 1 ms costs: [x64](https://github.com/mkusaka/ritsu/actions/runs/52577304289), [ARM](https://github.com/mkusaka/ritsu/actions/runs/52577309748). |
| p99 and throughput with 8 and 12 workers | Check client capacity at 16 KiB. Defer the paid run until the CPU gap has a credible remedy. |
| Sockets and timers within 20 ms when all workers block | The Linux sample met the limit. Repeat after changing the lookout. |
| Shutdown proof and long soak | The [proof](task-core-shutdown.md) found that a successful shutdown could leave a future to another thread, now fixed. Links to the runtime are tested, not proved. The [earlier soak](core-soak.md) used a different version. |
| [Security at rehearsal](task-core-stage2.md#security-at-rehearsal) | Every cited test has a counterpart or a [named way to run it](audit-rehearsal.md). Run them on the core that replaces |

See the [next experiments](task-core-shards.md#next-experiments) and [roadmap](plan.md#planned-and-not-started).

## In work

| Subject | Question | Where |
| --- | --- | --- |
| Proofs of whole protocol machines | HTTP/1.1, HTTP/2 (streams, frames, HPACK), WebSocket, the TLS transport, the client with its pool. So far steps are proved, not the machines | [Roadmap](proof-roadmap.md) |
| Proofs of the new core | Sleep and wake, readiness, timers, scopes | [Roadmap](proof-roadmap.md) |
| HTTP/2 output | Many streams on one connection cost far more CPU than hyper. Do writes that end when they are accepted close the gap, or is one task for each stream the wrong shape? | [Measurement](https://github.com/mkusaka/ritsu/actions/runs/52579609012), [branch](https://github.com/mkusaka/ritsu/blob/exp/h2-connection-budget/docs/http2-api.md) |
| HTTP/3 as an experiment | Framing and QPACK without a dynamic table, proved as they are written | [Comparison](proof-roadmap.md) |
| Looking outside | Scheduler, HTTP/2 output, limits for each connection, I/O and ways to prove, against other systems and papers, each with a prototype | [Scheduler](research-scheduler.md), [HTTP/2 output](research-http2.md), [limits for each connection](research-isolation.md), [I/O](research-io.md), [ways to prove](research-verification.md) |
| A socket removed during delivery | On an experimental driver this hid a runnable task. Does the driver on main allow it? | [Replay](https://github.com/mkusaka/ritsu/blob/exp/price-of-help/docs/price-of-help.md) |
| Time of CI | A full run took 41 minutes, 13 of them waiting for one runner | [Causes](ci.md) |

## Known problems

| Problem | Effect | State |
| --- | --- | --- |
| HTTP/2 is slower than hyper | With 100 streams 58–74 thousand small replies/s against at least 112 thousand, serial CPU/reply 1.6–2.0 times that of hyper on Tokio (four ARM hosts) | Compiled for tests only. See HTTP/2 output above |
| Uses that need care, limits still to come | See the page | [Design review](security-design.md) |
| Inherited descriptors on macOS, permits of forgotten waiters | A child process can keep a socket. `mem::forget` on a waiting acquire loses its permit | Limits, see the [audit](security-runtime.md) |

## For the owner to decide

- ALPN `http/1.1` by default for HTTP servers in `ritsu-tls`, and optional limits for connections per address and for the total time of a client request in `ritsu-http`. See the [audit](security-protocols.md).
- Replacing the present core, when the conditions are met or when only the second one is missed.
- HTTP/2, see the [questions](http2-design.md#questions-for-the-owner): a common request type beside `Exchange`, the budgets by default, and what has to be gained.
- Whether to expose tenant keys and budgets in `ritsu-http`, and what to reserve before authentication. See [fair admission](fair-admission.md).
- A filter for resolved addresses on `TcpConnector`, and whether `LocalExecutor` contains the panic of a task. See the [design review](security-design.md#what-a-program-has-to-do-itself).
- HTTP/3 on Quinn with a layer of our own that is proved, as the [roadmap](proof-roadmap.md) proposes.
