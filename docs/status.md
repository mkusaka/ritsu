# Where the work stands

Updated 2026-12-29, 18:12 JST. One page for what is open now. Finished work leaves this page: the reasons are in the
[decision log](decisions.md), the order of the work in the [roadmap](plan.md), the evidence on the linked pages.

## In one minute

- **Goal:** a new task core that is at least as good as the better one of the present core and Tokio in CPU, p99 and throughput, proved, and as simple as possible.
- **It does not meet its [conditions](task-core.md#conditions-for-replacing-the-present-core) yet.** The present core stays the default.
- The form changed on 29 December: one event queue for each worker instead of one shared queue. It is built and is being measured. It is not on main.
- Largest open question: CPU for each reply under a small load.

## The new task core

Ratios to the better one of the present core and Tokio. At most 1.03 is needed for p99 and CPU, at least 0.97 for replies/s.

| Condition | Shared queue, on main | One queue for each worker, trial | State |
| --- | --- | --- | --- |
| 1. p99, 8 and 12 busy workers | 3.4 and 4.0. With the best way of spreading 1.5 and 1.6 ([paid run](task-core-tail.md)) | Two workers only: 0.90 to 1.07 with 1,000 connections, 0.89 to 0.98 with 64 | 8 and 12 workers not measured |
| 2. CPU for each reply, small load | Single requests 1.06 to 1.33, bursts 1.01 to 1.16, uneven bursts up to 1.36 ([x64](task-core-balance.md)) | Single requests 1.02 to 1.27, bursts 1.10 to 1.39 | **Not met, the cause is known in part** |
| 3. Replies/s, busy | 0.93 and 0.94 with 8 and 12 workers | Two workers: 0.91 to 1.05, with 16 KiB 0.84 to 0.95 | Not met on x64 |
| 4. Sockets and timers while all workers are blocked | Never, before one returns | Within 20 ms in the first tests, on macOS | Current candidate tested on Linux, see results below |
| 5. Shutdown proved, long soak passed | Neither | Neither | Waits for the form. A [soak](core-soak.md) of an older version found nothing in 5 hours |

The two columns come from different runs, and the trial is not the code that is measured now. Compare each with its own reference, not with each other.

**What the current candidate shows**

The [two-worker screen](progress.md#2026-12-29--two-worker-screen-and-outstanding-checks)
still misses the CPU target. Only 28/77 x64 and 33/77 arm64 scenario/metric
pairs cleared the duplicate check. Removing the lookout and delivery threads
together cuts CPU on x64 but loses help for blocked workers. The cost of
each thread separately is open. The earlier shared-queue model missed the cost
of moving a connection between workers.

**Next**

1. Finish the arm64 ablations and compare with x64. Repeat undecided cells before using them.
2. The simplest form that meets the limits. Rules that nothing needs go.
3. One paid run with 8 and 12 workers, only when the CPU has a way to its limit.
4. The proofs of sleeping, help and shutdown for the new form. Those of the old form do not cover it.
5. A soak and the overload run of the version that will replace. Then the owner decides about the [replacement](task-core-stage2.md).

Everything that is planned, with what it waits for, is in the [roadmap](plan.md#planned-and-not-started).

## In work

| Subject | Question | Where |
| --- | --- | --- |
| One event queue for each worker | Record a measurement or a broken guarantee for each rule retained | `measure-shard` and `measure-shard-ablations`, see [results](progress.md#2026-12-29--two-worker-screen-and-outstanding-checks) |
| Calls of user code in another order | Classify 37 new survivors so far on the older a9f3b6de baseline. Parts 3, 4 and 6 flagged 13, 14 and 10. Recheck against main before counting gaps. Three parts still running | [Run](https://github.com/mkusaka/ritsu/actions/runs/52471012593), [list](mutation-gaps.txt) |

## Known problems

| Problem | Effect | State |
| --- | --- | --- |
| HTTP/2 | Serial CPU/reply was 1.24–1.25 times Tokio in the [hyper pilot](http2-measure.md). Busy cases hit client limits | Cause open. Separate HPACK review unfinished |
| The nightly seeds hit the 90-minute limit on 29 December | Coverage incomplete | [Split drafted](progress.md#2026-12-29--two-worker-screen-and-outstanding-checks), workflow and timings pending |
| Local stable Clippy 1.100.0 | `bash scripts/check.sh` stops at `crates/ritsu-check/src/derive.rs:348` on `manual_is_multiple_of` | Seen at `21b30099`. Landing uses 1.101.0 |

| CI is slow when runners are short | Median 15.9 minutes for a run, before 15.3. A push gets its answer after 18.8 instead of 24.3 | [Causes](ci.md). Other packing brought nothing |
| Proofs took 18.6 instead of 13.0 minutes with the new Verus | Longer runs, if it stays | Watched. Suites that did not change were slower in the same run |
| Broken links | [progress.md](progress.md) and two in the pages of the task core | Small, open |

## For the owner to decide

- Replacing the present core, when the conditions are met or when only the second one is missed.
- HTTP/2, see the [questions](http2-design.md#questions-for-the-owner): a common request type beside `Exchange`, the budgets by default, and what has to be gained.
- Whether to expose tenant keys and budgets in `ritsu-http`, and what to reserve before authentication. See [fair admission](fair-admission.md).
