# A wake is not a handoff on one CPU

**Do not build a wake-only trial.** Present Ritsu and Tokio give the I/O worker frequent short turns, usually around a compute boundary. They do not get immediate preemption on every wake. The shared prototype already separates compute from I/O and already sleeps. Its waiter wakes but can wait through several compute turns. With owned queues, much of the delay has no preceding sleep to shorten. Even a perfect handoff at the next compute boundary misses both targets in both layouts in the fixed-cost replay below.

## What the workers do

Use the [quota workload and validity rules](one-cpu-tail.md#workload-and-screen): two server workers pinned together, separate client, 64 connections at 20,000/s, one task computing for 100 µs **wall time** per poll before yielding. Compare p99 **and** p99.9 with 1.10× present, not with Tokio; roughly 200/220 µs for the design screen. In the [earlier uninstrumented ARM64 comparison](one-cpu-tail.md#matched-follow-up-none-of-the-trial-arms-passes), the qualified host had 167/196 µs present and 198/232 µs Tokio. Its limits were about 184/216 µs. Do not treat traced latencies as those numbers.

These are **observations inside** [trace 52852759536](https://github.com/mkusaka/ritsu/actions/runs/52852759536), `3622d2f6`, Linux 7.0 ARM64, stable 1.101.0. The original job lost paired calibration. Host 3 below; host 1 repeats the pattern. Count complete `sched_switch` intervals in the two-second client window, not application turns, epoll calls or process-wide activations. Slice and wake-to-run are p50/p99 in µs. A sleep requires a blocking switch-out, a recorded `sched_wakeup` and switch-in; runnable exits (R or R+) do not count. Wake/poll means matched socket notification / first read poll, not kernel wakeup.

| Arm, worker | Compute ends | Wake / poll | Slices | Slice | Sleeps | Wake-to-run | Within 10 µs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Present 0 | 10,172 | 19,988 / 19,988 | 15,905 | 135/177 | 0 | — | — |
| Present 1 | 0 | 19,999 / 19,999 | 15,888 | 23/60 | 15,883 | 63/103 | 4,792 |
| Tokio compute | 12,014 | 0 / 0 | 14,909 | 108/210 | 0 | — | — |
| Tokio I/O | 0 | 39,996 / 39,996 | 14,911 | 47/134 | 14,909 | 87/198 | 3,211 |
| Shared 1 | 14,400 | 0 / 0 | 2,281 | 686/946 | 0 | — | — |
| Shared 0 | 0 | 40,000 / 40,000 | 2,299 | 294/444 | 2,296 | 678/932 | 193 |
| Owned 0 | 6,708 | 18,187 / 19,925 | 2,709 | 214/1,063 | 897 | 1.5/820 | 858 |
| Owned 1 | 6,718 | 18,219 / 19,926 | 2,719 | 212/1,061 | 904 | 1.5/817 | 875 |

* **Present:** [the server](../perf/baseline/src/bin/server.rs) alternates echo owners and fixes compute on 0. [Dispatch](../crates/ritsu/src/executor.rs) looks before requeueing the self-wake; [the owner poller](../crates/ritsu/src/io/worker.rs) checks after 50 µs or 255 turns and blocks when idle. Worker 0 made 15,214 observed epoll returns and served its own half rather than waiting for worker 1. There were 9,188 direct switches to the peer within 10 µs after compute ended. The fallback reactor delivered no matched read wakes.
* **Tokio 1.55.0:** [yield_now](https://docs.rs/tokio/1.55.0/src/tokio/task/yield_now.rs.html) defers the task. With no other work, the [worker](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/worker.rs.html) searches, tries `park_yield`, then wakes deferred tasks. A [zero-timeout driver miss](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/park.rs.html) need not enter epoll. On resuming work the last searcher calls `notify_parked_local`; for `PARKED_DRIVER` this can unpark via the I/O waker. Neither eager unstable handoff nor OS yield is necessary. The compute worker had **zero** observed epoll returns but 11,501 switches to the peer within 10 µs of compute end. Its peer received 51,628 epoll events for about 40,000 reads, consistent with extra bells; the probes count events, not their file descriptors. Compute never changed worker in this window, not an affinity guarantee.
* **Shared lazy:** [the worker](../crates/ritsu-core-proto/src/runtime.rs) can re-run a lone self-wake without spare work. While [the parked worker holds the role](../crates/ritsu-core-proto/src/duty.rs), [a failed look](../crates/ritsu-core-proto/src/driver.rs) returns without a syscall. Again zero compute-worker epoll returns, but only **32** peer switches near compute end. The I/O worker slept for a median **9.24 µs**, almost Tokio's **9.68 µs**. In 2,065 of 2,296 wake-to-run intervals it was still waiting at a compute end; from the first such end to running took another **585 µs** at median, versus **2.8 µs** Tokio and **8.3 µs** present. In the first 50 µs of each monotonic millisecond began 1,936/2,299 I/O slices versus 1,101/14,911 Tokio and 825/15,888 present. Host 1: 1,939/2,153 shared; median wake-to-run 633 versus 87 and 47 µs. This looks like waiting for a periodic interrupt, not waiting for another socket edge.
* **Owned:** the busy look can check its shard, but callbacks, publication, stealing and the lookout can separate wake from poll. The lookout provided the remaining 3,445 wakes. The single compute stream changed worker **1,792** times. Of 5,428 worker slices, **3,626 ended runnable**. Fast returns after actual sleep are common here and coexist with millisecond tails. This is the opposite of a uniform loss of sleeper credit.

Three inspectable examples from the same capture, not percentile estimates. Set the TCP readiness mark to zero. In each case the peer had blocked before readiness, then woke promptly but did **not** run immediately. Client latency also includes time outside this interval.

| Arm, client sequence | Kernel wake | Compute ends while waiting | Switch in | Read wake | First poll | Client latency (µs) |
| --- | ---: | --- | ---: | ---: | ---: | ---: |
| Present 141733921174 | 7.72 | 61 | 109.20 | 113.32 | 114.72 | 144.12 |
| Tokio 115964117252 | 6.64 | 82, 183 | 185.32 | 194.92 | 216.12 | 231.56 |
| Shared 197568496199 | 8.16 | 88, 188, 289, 389, 490, 590, 691 | 787.65 | 804.61 | 808.29 | 839.37 |

## Why a sleeping thread can wait

Upstream Linux **v7.0** is a reference, not a readout of the runner's scheduler state. In [fair.c](https://github.com/torvalds/linux/blob/v7.0/kernel/sched/fair.c), positive lag means owed service: weight × (average virtual time − entity virtual time). An eligible entity competes by virtual deadline. `update_entity_lag` bounds saved lag and `place_entity` accounts for the changing average. With the [default features](https://github.com/torvalds/linux/blob/v7.0/kernel/sched/features.h), deferred dequeue lets negative lag decay; sleeping does not earn unbounded priority. A short run by an often-blocked worker can leave it eligible against a continuously running peer. But `wakeup_preempt_fair` considers eligibility, deadlines and current slice protection. `PREEMPT_SHORT` compares requested slices, not the last observed CPU bursts.

Even winning that comparison is not a switch. With lazy preemption enabled, [resched_curr_lazy](https://github.com/torvalds/linux/blob/v7.0/kernel/sched/core.c) can set a remote flag without a reschedule interrupt. [Return to user mode](https://github.com/torvalds/linux/blob/v7.0/kernel/entry/common.c) checks pending rescheduling. A syscall at a poll boundary can therefore matter even when the socket already woke the peer. The switch phase, epoll counts and boundary alignment support this explanation. **Not observed:** the runner's preemption mode, per-entity lag, reschedule bit, individual bell writes or exact interrupt source. Trace those before claiming a specific kernel decision. The measured continuous intervals are not a configured quantum.

## Prediction and bound

The smallest candidate is to leave the ordinary waiter in place and, only above CPU count, notify a parked peer via its existing bell after a long self-waking turn, before taking another one. No worker permit, stealing prohibition, new wait set or `sched_yield`. In shared mode the peer may already be kernel-runnable while still logically parked. In owned mode a bell does not transfer a shard. The optimistic prediction grants the switch even if the bell would coalesce or the scheduler would decline it.

```sh
# From the repository root, set host to each extracted baseline-quota-trace-N:
python3 -B perf/onecpu_handoff.py "$host"/trace-{ritsu,tokio,proto-lazy,proto-lazy-shards}-0
python3 -B perf/test_onecpu_handoff.py
```

[Reducer](../perf/onecpu_handoff.py): retain the original [join checks](../perf/quota_trace.py). For each observed sleep ending with kernel wake A and switch-in S, save the interval from the first compute end in [A,S) to S. For each joined request subtract only overlap with the eventual waker's ready-to-notice interval and poller's notice-to-first-poll interval. Never discount time before readiness, double-count a batch, or infer a missing notice. Rerank all joined requests. **Instant** grants [A,S) instead. **Floor** removes *all* measured runnable wait, even without sleep or a matching notification. With nonnegative service, queue and outside residuals fixed, each request under any wait-only improvement is at least this long, so the same holds for each order statistic. This is not a lower bound on a different schedule that also reduces backlog, changes ownership or changes the time from first poll to reply.

| Old trace, host | Joined / 40,000 | Recorded p99/p99.9 µs | Boundary | Instant | Floor |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shared 1 | 39,983 | 847/992 | 332/384 | 332/384 | 332/384 |
| Shared 2 | 39,999 | 830/1,000 | 285/381 | 285/381 | 285/374 |
| Shared 3 | 40,000 | 839/986 | 277/324 | 277/324 | 276/321 |
| Owned 1 | 39,869 | 1,798/3,000 | 1,783/3,000 | 1,783/3,000 | 1,176/1,907 |
| Owned 2 | 39,870 | 1,293/2,789 | 1,292/2,789 | 1,292/2,789 | 1,065/1,326 |
| Owned 3 | 39,851 | 1,644/2,979 | 1,644/2,979 | 1,644/2,979 | 1,150/2,004 |

Counterexamples to a guarantee: two self-waking computations can leave **no** sleeper. With a sole active worker, arrivals every 50 µs during a 1 ms poll can wait nearly 1 ms before a boundary; a worker blocked in user code might never reach it. A 1 ms patrol cannot substitute for a 220 µs deadline; keep independent rescue and do not pin the only runnable permit. Below one CPU, exhausting 50 ms per 100 ms can leave both workers throttled for about 50 ms. No bell supplies bandwidth. These are schedule examples, not measured help regressions or a proof about arbitrary futures.
