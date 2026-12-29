# Where the work stands

Updated 2026-12-29, 22:20 JST. One page for what is open now. Finished work leaves this page: the reasons are in the
[decision log](decisions.md), the order of the work in the [roadmap](plan.md), the evidence on the linked pages.

## The new task core

**Keep the current runtime.** The [per-worker queue experiment](task-core-shards.md)
missed the small-load CPU target. The early two-worker trial looked promising,
but the controlled runs could not settle p99 at 1,000 busy connections.

| [Replacement condition](task-core.md#conditions-for-replacing-the-present-core) | What remains |
| --- | --- |
| CPU/reply under light load | Reduce periodic checks while preserving help within about 1 ms. Measure single requests and bursts alongside p99. |
| p99 and throughput with 8 and 12 workers | Check client capacity at 16 KiB. Defer the paid run until the CPU gap has a credible remedy. |
| Sockets and timers within 20 ms when all workers block | The Linux sample met the limit. Repeat after changing the lookout. |
| Shutdown proof and long soak | Both must cover the eventual candidate. The [earlier soak](core-soak.md) used a different version. |

See the [next experiments](task-core-shards.md#next-experiments) and [roadmap](plan.md#planned-and-not-started).

## In work

| Subject | Question | Where |
| --- | --- | --- |
| Callback ordering | Recount after the 14 regression tests before classifying outstanding cases | [Run](https://github.com/mkusaka/ritsu/actions/runs/52522976348), [pre-change counts](checking.md#callback-order-results), [inventory](mutation-gaps.txt) |
| Lookout under light load | Does rest as soon as all workers sleep save CPU without a worse p99? | [Rules fixed before the runs](https://github.com/mkusaka/ritsu/blob/exp/lookout-light-load/docs/lookout-light-load.md) |

## Known problems

| Problem | Effect | State |
| --- | --- | --- |
| HTTP/2 | Serial CPU/reply was 1.24–1.25 times Tokio in the [hyper pilot](http2-measure.md). Busy cases hit client limits | Cause open. Separate HPACK review unfinished |
| Known attacks that wait for the HTTP/2 driver | None on the shipped protocols. The driver must bound decoded heads, input after an error and idle time | [Audit](security-protocols.md), [acceptance tests](http2-design.md) |
| Inherited descriptors on macOS, permits of forgotten waiters | A child process can keep a socket. `mem::forget` on a waiting acquire loses its permit | Limits, see the [audit](security-runtime.md) |
| CI is slow when runners are short | Median 15.9 minutes for a run, before 15.3. A push gets its answer after 18.8 instead of 24.3 | [Causes](ci.md). Other packing brought nothing |
| Proofs took 18.6 instead of 13.0 minutes with the new Verus | Longer runs, if it stays | Watched. Suites that did not change were slower in the same run |
| Broken links | [progress.md](progress.md) and two in the pages of the task core | Small, open |

## For the owner to decide

- ALPN `http/1.1` by default for HTTP servers in `ritsu-tls`, and optional limits for connections per address and for the total time of a client request in `ritsu-http`. See the [audit](security-protocols.md).
- Replacing the present core, when the conditions are met or when only the second one is missed.
- HTTP/2, see the [questions](http2-design.md#questions-for-the-owner): a common request type beside `Exchange`, the budgets by default, and what has to be gained.
- Whether to expose tenant keys and budgets in `ritsu-http`, and what to reserve before authentication. See [fair admission](fair-admission.md).
