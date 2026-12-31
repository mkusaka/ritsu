# Serve events on the CPU already running a worker

Try B on Linux, not a new default. The [one-CPU traces](one-cpu-tail.md) put 777–792 µs of the shared lazy p99 band before the waking worker got CPU. Shards also paid after the wake. A successful look alone is not success: measure which worker polls the reader and when.

## Choice before screening

* **A: limit workers taking tasks.** [Go 1.25](https://github.com/golang/go/blob/go1.25.0/src/runtime/proc.go) hands off processors at known blocking boundaries and can retake them. We cannot see inside a future. Keeping the only permit across a poll can strand the runtime; revoking it after a patrol can both miss a 200 µs budget and oversubscribe a long computation. Releasing it before poll no longer limits execution. A startup cap also wastes later increases in quota. Reject.
* **B: let scheduled workers check all queues.** Like [Tokio 1.55.0's worker maintenance](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/worker.rs.html), use a bounded turn interval, also checking elapsed time for expensive polls. Do not wait for the shared role, skip a sleeping shard, or depend on which thread runs after a yield. A zero-timeout wait on the ordinary queue could consume a park or shutdown bell. Instead give each driver one extra epoll set only when oversubscribed. Keep the bell and timerfd with the blocking waiter; monitor the socket set there **level triggered**, so a partial drain stays visible. Busy workers take socket edges only and also check due timers. Trust [Linux epoll nesting and readiness](https://man7.org/linux/man-pages/man7/epoll.7.html). A raced empty look is harmless. Registration can now fail for another descriptor or nesting limit; propagate errors. Costs: an extra wait at idle wake, and up to one batch per live driver per look.
* **C: combine A and B.** Scans do not release a stuck processor, and spare management does not protect a bell. Reject the combined protocol. Keep existing idle waits, patrol, lookout rescue and shutdown rather than inventing a second handoff. A stale or missing parallelism hint can miss the saving or waste scans, not disable a worker or waiter. Neither design recovers CPU during cgroup throttling or preempts a poll.

## Criteria

Predict fewer off-CPU waits and local read polls, not a particular speedup. Compare two workers at 20k/s with the [same quota validity and paired limits](one-cpu-tail.md#workload-and-screen) on both architectures; require **both p99 and p99.9 ≤1.10× present** at one and half a CPU. Keep the two-CPU busy, light and blocked-worker controls; no regression against the corresponding unmodified layout, retain absolute help limits. Inspect counts separately: no extra scans, descriptors, queue operations or wakes in the ordinary path. Reject lost bells, stalled roles or shutdown, duplicate delivery, a hidden runnable during a callback, or a changed enough-CPU work loop. No decision on noisy, incomplete or uncalibrated samples. Local tests and replays cannot qualify timing.

## Protocol and scope

The `few-cpus` feature selects the trial only on Linux when `available_parallelism()` at construction succeeds and is strictly smaller than the worker count. Selection happens before publication. The builder fails rather than publishing a partially split driver. Each worker chooses the same constant specialization for work and retirement. With enough CPUs there is no extra epoll descriptor or per-turn mode test. This claim excludes startup, binary size and the opt-in counters themselves.

The shared role remains exclusive for **blocking** waits; shard owners still wait on their own queues. `try_park`, token consumption, handover and the exit paths do not change. A bell between park and kernel entry remains pending in the outer set. A busy look cannot remove that edge or a timer alarm, even when racing the owner's return. The owner follows its private wait with a nonblocking inner pop: another worker may have emptied the set. The source key and the existing timer and readiness locks still determine which wakers detach. Repeated readiness is not another right to poll a future.

At the first boundary after 50 µs or 64 turns, scan each live driver even if the local shard is empty. The lookout gate covers the bounded pops and detachment, not dispatch. `stop` takes that same lock before driver closure on last exit or timeout. A scan already detached may still deliver; it must pass the ordinary stop check before polling. No worker-count permit, role or gate spans a callback. Publish a movable self-wake for rescue before calling any waker. Keep movable read wakes on the collecting worker; if the same self-wake still heads its FIFO, move it behind this batch. Do not move an unrelated head. This is a local preference, not affinity: pins, concurrent steals, coalesced notifications, a stalled callback and cancellation still apply. In particular, a wake does not preempt a running poll. The old lookout still handles workers that stop reaching boundaries.

`proofs/split_wait.rs` is an abstract Verus induction for private bells, bounded pop accounting and stop exclusion, not a proof of the Linux implementation. `tests/split_wait.rs` explores park, a foreign scan, blocking and stop in Loom with six faulty variants. The source checks in `scripts/duty-proof.py` pin the critical wiring. `tests/active_reader.rs` checks actual wake and first-poll thread identity with a blocked peer on one-CPU Linux; the epoll unit test checks a private bell and a one-entry drain. None proves scheduling fairness or bounds arbitrary user code.

## Recorded-cost replay

Run `python3 -B perf/few_cpus.py trace-proto-lazy-0 trace-proto-lazy-shards-0` on the raw host 2 directories of [52852759536](https://github.com/mkusaka/ritsu/actions/runs/52852759536). Keep the actual compute-end timestamps. Where the next boundary beats the request's recorded runnable wait before wake, substitute that interval, keeping **all** service, publication, queue and outside residuals. In the local variant remove post-wake off-CPU time on those requests only. Preserve unmatched requests in the joined set and rerank, not just the old tail band.

| Queue | Earlier boundary / joined | Recorded p99 / p99.9 µs | Scan only | Scan + local poll |
| --- | ---: | ---: | ---: | ---: |
| Shared | 25,011 / 39,999 | 830.44 / 1,000.20 | 325.60 / 395.96 | 325.60 / 395.96 |
| Own | 17,955 / 39,870 | 1,292.69 / 2,789.05 | 1,207.01 / 1,800.53 | 1,198.45 / 1,776.85 |

These fixed residuals still miss the limit. This is neither a latency prediction nor a lower bound: it neither simulates changes in runnable competition or FIFO depth nor adds syscall costs. The original traces lack adjacent untraced calibration. Test whether the residuals themselves change before considering adoption.

## Screen matrix

Use `prototype.yml` on `ubuntu-24.04` and `github-arm64`, three hosts each, two workers, five complete rotating rounds of 10 s. The arms are `ritsu,tokio,proto-lazy,proto-lazy-shards,proto-lazy-few,proto-lazy-few-shards`. The last two add only `few-cpus` to the corresponding control build. Use `quota` for one and half a CPU; require nonzero throttling on the latter. In `any`, repeat all six arms with `@c1` and `@c2` for `tail-busy|tail-block|single-5000(-64)?|blocked-worker-(first|series)`. The blocked socket and light cells compare all six; the separate first/series movable-child probes apply only to prototypes. Keep the [help, launch and rate limits](shard-lookout.md), including 12 ms first and twice lazy series; flag any degradation for repeat, not adoption. Report each host's median of same-round ratios to present and to its layout control. Reference IQR above 10%, launch p99 over 100 µs, invalid placement, missing samples or wrong replies disqualify a cell. Use `quota-trace` separately (one 2 s round per host); check calibration and joins as for the [original trace](one-cpu-tail.md), then compare `trace_local_polls / trace_matched_wakes`, actual `sweeps`, readiness-to-wake and wake-to-poll residuals. No counters in the timing arms.

## Enough CPUs: count the selected path

Linux ARM64, official Rust 1.101.0, `02a72f5d`, two workers on CPUs 0 and 1. For `turn_counts` run `taskset -c 0,1 cargo +stable test --locked -p ritsu-core-proto --features counters,lazy-role --test turn_counts -- --nocapture`; repeat with `few-cpus` instead of `lazy-role`, then both with `,own-event-queues` appended. For each layout and build, 1,000 self-wakes cost **1,000 polls and 1,000 queue locks**. Calls, offers, moves, sleeps, lookout locks, fetches and role misses were all zero. Both trials recorded **zero sweeps**. At one CPU the empty-shard control path in the trial counted 16 sweeps (no active sources to fetch); the empty shared driver correctly skipped them.

Run the [server-only harness](echo-cost.md) at the same revision with the switch off and on:

```sh
for flag in --few-cpus ''; do
  taskset -c 0,1 python3 -B perf/echo-cost.py --ref 02a72f5d --core proto-lazy \
    --core proto-lazy-shards --op echo --mode park --mode stream --sizes 512 1024 2048 $flag
done
```

The complete series validated all 24 samples twice. Both builds used only `Asleep<false>`. Across every size and mode the shared layout made **1 epoll creation, 4 control calls, 1 eventfd and 1 timerfd**; shards made **2, 6, 2, 2**, respectively. Neither armed a timerfd or executed a split wait or sweep. In the parked shard runs `Duty::sleep_owned` counted **111,943 and 223,559** exclusive instructions at 1,024 and 2,048 replies in *both* builds (109 per incremental reply). An earlier incomplete series failed the park detector and is not used.

| Echo | Control Ir/reply, early → late | Trial Ir/reply, early → late |
| --- | ---: | ---: |
| Shared, stream | 572.30 → 567.76 | 562.42 → 560.89 |
| Shards, stream | 560.79 → 554.03 | 550.80 → 567.97 |
| Shared, parked | 4,199.13 → 3,730.61 | 3,687.99 → 4,354.87 |
| Shards, parked | 3,066.03 → 3,091.77 | 3,119.10 → 3,238.07 |

The unchanged counts are **scheduler operations and kernel setup**, not a claim of identical whole-process instructions. Shared parked slopes drift beyond 5% in both builds; the patrol and `has_work` counts vary. The late parked shard total is 4.7% higher even with identical owned sleep cost. Inlining also differs (`enter_owner` has a separate symbol in the trial). Retain the two-CPU timing guard. No local CPU or latency inference.
