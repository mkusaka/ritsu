# Help queued tasks, not every active worker

**Proposal: keep the present runtime. Try next a direct handoff for one known
I/O wake, with fast inspections only for published work.** Keep the experimental
core's per-worker driver queues, movable `Send` tasks, independent lookout and
callback threads. Don't require a blocking annotation or dedicate a CPU.
In a replay of 500 isolated wakes this removed 500 FIFO round trips and 118
of 142 modeled inspections. Bursts saved no queue traffic. **No CPU or p99
win has been measured.** A slower check of a blocked socket could sink it.

**Read** means inspected source or existing results. **Reported** means an
author's claim, not reproduced here. **Run** means the test below. Costs,
risks and verdicts are inferences for Ritsu, not rankings of other runtimes.

## What would rule each out first

No new public API. Check correctness and isolation first, then p99 and rescue,
then CPU and throughput. Extra capabilities don't compensate for a miss.

1. **Direct handoff plus separate deadlines.** Drop if a callback can hold a
   selected neighbour, if a queued wake can miss fast coverage, or if fewer
   than half the regular single-request scans disappear. A typed wake can
   avoid a queue trip on the worker as well as a lookout wake. The cost is
   identifying it and shortening the alarm on fallback. Require the CI gates
   below before considering adoption. **Try next.**
2. **Private latest wake until declared blocking.** Drop if an unannounced
   stop hides one task. Read: [Tokio's local slot](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/worker.rs#L1374-L1405)
   avoids notification on first fill; [block_in_place](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/worker.rs#L481-L500)
   evacuates it before lending the core. A cheaper local path, but neither a
   spare thread nor stealing can see a private wake inside a stopped callback
   (run below). Reported: [stealable slot reverted for performance](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/CHANGELOG.md#L534-L537).
   Reopen only with enforced publication before every user boundary. **Reject.**
3. **Global runnable queue and relay.** Drop if the relay needlessly calls
   a sleeper for a lone useful turn or cannot recover I/O independently.
   Read: smol's [executor](https://github.com/smol-rs/async-executor/blob/a75cad623bd5c6c80ab19a5befb3d9b93a79bfcd/src/lib.rs#L352-L360)
   publishes globally; a [ticker](https://github.com/smol-rs/async-executor/blob/a75cad623bd5c6c80ab19a5befb3d9b93a79bfcd/src/lib.rs#L913-L962)
   tries to notify before running even the last task and relays on drop.
   Notification coalesces, but a sleeping peer can still wake for nothing.
   [async-io](https://github.com/smol-rs/async-io/blob/df4a2bae35260709b7487afb1b304ba51960412a/src/driver.rs#L50-L96)
   checks reactor progress separately, backing off to 10 ms. Borrow that
   separation, not a shared queue write per wake. Reopen if a matched burst
   test needs the fan-out and idle peer wakes don't rise. **Reject.**
4. **Kernel blocking notifications.** Drop if a busy poll is indistinguishable
   from progress. Read: Linux [sched_ext](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/Documentation/scheduler/sched-ext.rst#L467-L516)
   reports scheduling contexts, even a donor under proxy execution, not Rust
   turns. A computing worker need never sleep. [Scheduler removal](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/Documentation/scheduler/sched-ext.rst#L48-L66)
   restores fair scheduling. Still need a fallback, plus host policy and a
   trusted event path. Reopen for a managed fleet only if hints improve
   rescue with that fallback intact and pay for themselves. **Reject.**
5. **Allocate cores on persistent backlog.** Drop if it reserves a polling
   core. Reported: [Shenango §4.1.1, Algorithm 1](https://www.usenix.org/system/files/nsdi19-ousterhout.pdf)
   samples every 5 µs on a dedicated IOKernel core. Read: [cores.c](https://github.com/shenango/shenango/blob/09cdab31ef0f755799c1461c2adb4aa9d20d6a00/iokernel/cores.c#L687-L763)
   compares consumption to the previous producer position, skipping newly
   waking threads. This distinguishes persistence from rapid turnover, but
   two samples at our 700 µs could already miss 1 ms. Reopen for shared
   host-wide allocation with an existing I/O core, not per runtime. **Reject.**

## Why target both the worker and the lookout?

Read: [controlled x64 singles](task-core-shards.md#controlled-comparison-with-two-workers)
needed 1.249× present CPU/reply and 1.316× Tokio at 5k/64. Reaching 1.03×
Tokio there takes a 21.7% cut. [Later thread estimates](https://github.com/mkusaka/ritsu/blob/a261ebbb/docs/isolated-replies.md)
leave the workers alone above target on three hosts. Don't subtract a traced
thread from a different run or equate wake counts with context switches.
The shared driver at `633ff09d` differs from the proposed control, the [700 µs
sharded experiment](https://github.com/mkusaka/ritsu/blob/1d907354/crates/ritsu-core-proto/src/driver/lookout.rs), not the shipping core.

Read: [hyper](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/src/proto/h2/server.rs#L266-L320)
submits stream work as [h2](https://github.com/hyperium/h2/blob/ea0a5d529280a74f133f9b2ab7ca689f2e378820/src/server.rs#L425-L439)
drives the connection. One socket event need not mean one runnable. Only
skip the queue for the notification itself, never for children it spawns.

## Run: how much work can the shortcut remove?

[Integration test](../crates/ritsu-core-proto/tests/scheduler_research.rs), stable 1.101.0, macOS arm64:

```sh
cargo +stable test --locked -p ritsu-core-proto --test scheduler_research -- --nocapture --test-threads 1
```

Real `task::new`, `Wake`, `Runnable::run` and abort; single-thread stand-ins
for dispatch, driver and peer. One fresh suspended task per reply, one wake
and one completion. Replay `[0, 100 ms)` in virtual time, first arrival at zero,
scans first on ties, drain each batch immediately. No idle transition, OS,
contention or network. Control: publish all, scan every 700 µs. Trial: 4 ms
unless publication brings the deadline forward to at most 700 µs from now.

| Arrivals | FIFO pushes, control → trial | Scan wakes, modeled | Deadlines shortened, trial |
| --- | ---: | ---: | ---: |
| One per 200 µs | 500 → 0 | 142 → 24 | 0 |
| One per 50 µs | 2,000 → 0 | 142 → 24 | 0 |
| One per 200 µs, every tenth ineligible | 500 → 50 | 142 → 50 | 50 |
| Five together every ms | 500 → 500 | 142 → 100 | 100 |

Every push also costs a successful pop. A shortening can cost a timer call
or an interrupt: the burst could lose. Eligibility is an input, not a hit rate.
At all 4,000 integer offsets a queued task kept a fast deadline, including
one retry after a missed claim. Tests also covered older work, duplicate and
stale wakes and abort after selection. A forwarding waker scheduled its task
then checked visibility before returning: **1/1 hidden** when blindly trusted,
**0/1 guarded**. No actual thread was stopped. These are tests, not proofs.

## What the next stage costs

One private experiment across task registration, driver delivery, scheduler
and lookout. No extra thread. Budget a tagged waiter, scoped access to the
runtime's original waker and one deadline handshake. Count added bytes,
clones, queue locks and alarm calls; remove unconditional fast scans.

- At registration use `will_wake` against the current runtime task and store
  **the runtime's own clone** on a match. Exclude nested executors, foreign
  runtimes and local-only tasks. On leaving sleep let `Schedule` select the
  sole direct wake under the worker lock if open and next in FIFO order.
  Return that right straight to the loop, not a recursive poll. No intervening
  user code, including drops. Preserve Begin, scope, budget, pinned turns and
  shutdown checks. Otherwise publish normally, tail shared. At most one of
  the push/pop lock acquisitions goes away; the test doesn't model locks.
- Every movable publication, including remote, requeue and steal, must cover
  work before returning to user code. Serialize shortening with scan/recheck
  and rest; retry while work remains. A scan that sampled empty must never
  overwrite a producer's earlier alarm. Keep earlier timers, sleep recheck,
  independent callback delivery and idle rest. Two unchanged I/O samples
  could now take 8 ms nominally. OS service and free helpers are assumptions.
- Prove unique selection through cancellation/close and no uncovered queue;
  the [idle proof](task-core-idle.md) doesn't cover this. In Loom race a
  failed park, a blocked searcher and injection during recheck (adapt
  [Tokio #8852's regression](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/tests/rt_threaded.rs#L913-L1000)); removing recheck must fail.

Only after implementation on `1d907354` with unchanged benchmark sources
(`TRIAL` names that branch; the no-helper arm is never used for rescue):

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run prototype.yml --ref "$TRIAL" -f runner="$runner" -f groups='["lookout"]' -f only='.*' \
    -f runtimes=ritsu,tokio,proto-lazy+1d907354,proto-lazy+1d907354@h32,proto-lazy \
    -f traffic_control=proto-lazy+a431f999 -f workers=2 -f hosts='[1,2,3]' -f rounds=5 -f window=10000 -f checks=true
done
```

Use the [paired validity and rescue rules](https://github.com/mkusaka/ritsu/blob/1d907354/docs/price-of-help.md).
Require no p99 loss, rescue p99 ≤1 ms, blocked callbacks ≤20 ms, no idle
scan stream, >3% CPU saving on both 5k singles and [replacement parity](task-core.md#conditions-for-replacing-the-present-core)
on judged cells including bursts. Failed controls mean inconclusive. Stay in
stage 1; no paid 8/12-worker run, proof transfer or default change on counts.
