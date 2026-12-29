# Where the work stands

Updated 2026-12-30, 01:00 JST. One page for what is open now. Finished work leaves this page: the reasons are in the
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
| Callback ordering | All survivors have a reason or a test. Do the two new tests catch their swaps? | [Recount](https://github.com/mkusaka/ritsu/actions/runs/52549651883), [results](checking.md#callback-order-results), [inventory](mutation-gaps.txt) |
| HTTP/2 driver | Compiled for tests only. The seven h2spec differences stay, each with a reason and a test. The limits hold over real sockets and TLS too. Next: how a server chooses HTTP/2, its clock and the [open questions](http2-design.md#questions-for-the-owner) | [Design](http2-design.md), [case list](../scripts/h2spec.py) |
| HTTP/2 mutations | One of seven parts had ten survivors. Five have a test now and five a reason. Six parts run | [Inventory](mutation-gaps.txt) |
| Empty reads and executor bookkeeping of the present core | On one host they saved 13–17% and 6–8% CPU/reply of serial HTTP/2, but HTTP/1.1 missed its limits. Do four new hosts agree? | [Reads](https://github.com/mkusaka/ritsu/actions/runs/52556602648), [executor](https://github.com/mkusaka/ritsu/actions/runs/52556797724) |
| Preparing the replacement | Tests and the demo no longer choose workers. Shutdown and socket parts are there. A driver for a thread without a runtime works, its cost is being counted. The shutdown proof has begun | [Plan](task-core-stage2.md) |
| Lookout under light load | Does rest as soon as all workers sleep save CPU without a worse p99? | [Rules fixed before the runs](https://github.com/mkusaka/ritsu/blob/exp/lookout-light-load/docs/lookout-light-load.md) |

## Known problems

| Problem | Effect | State |
| --- | --- | --- |
| HTTP/2 | Serial CPU/reply was 1.24–1.25 times Tokio in the [hyper pilot](http2-measure.md). Busy cases hit client limits | Repeated empty receives explain a part, see the experiments above. Separate HPACK review unfinished |
| Known attacks on HTTP/2 | None on the shipped protocols. The test-only driver bounds decoded heads, input after an error and idle time. The same limits passed over loopback TCP and TLS | [Audit](security-protocols.md), [acceptance tests](http2-design.md) |
| Inherited descriptors on macOS, permits of forgotten waiters | A child process can keep a socket. `mem::forget` on a waiting acquire loses its permit | Limits, see the [audit](security-runtime.md) |
| CI is slow when GitHub's runners are short | Median 15.9 minutes for a run, before 15.3. A push gets its answer after 18.8 instead of 24.3 | [Causes](ci.md). Checks, fuzzing and the deep checks now run on machines outside the shared limit. Measure again |
| Proofs took 18.6 instead of 13.0 minutes with the new Verus | Longer runs, if it stays | Watched. Suites that did not change were slower in the same run |

## For the owner to decide

- ALPN `http/1.1` by default for HTTP servers in `ritsu-tls`, and optional limits for connections per address and for the total time of a client request in `ritsu-http`. See the [audit](security-protocols.md).
- Replacing the present core, when the conditions are met or when only the second one is missed.
- HTTP/2, see the [questions](http2-design.md#questions-for-the-owner): a common request type beside `Exchange`, the budgets by default, and what has to be gained.
- Whether to expose tenant keys and budgets in `ritsu-http`, and what to reserve before authentication. See [fair admission](fair-admission.md).
