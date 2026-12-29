# Can a single readiness wake skip the queue?

Stage 1 only. Compare the [700 µs socket-fix policy](price-of-help.md)
with deadlines alone and with deadlines plus direct handoff. No shipped change.
A queue round trip should cost one more worker lock; slower empty scans should
save wakeups. Prefer deadlines alone if they achieve the same result. An
untagged wake cannot defer help until the next poll: a wrapper can forward
then block before returning. Even a queue drained immediately may pay to arm.

## Invariants

- During a movable poll retain the runtime's own waker. On `will_wake` in
  the same runtime, store **our** clone, never the caller's. Nested `block_on`
  hides the worker; another Runnable masks the original. A false negative
  just publishes. A waiter on 64-bit targets grows from 16 to 24 bytes.
- Only a worker leaving sleep can consume one such callback alone. The
  ordinary wake transition must issue a Runnable. Under the queue lock,
  require open phase, open queue and no older movable or pinned work.
  Advance the same pinned turn. No more callbacks, drops of user values,
  driver looks or recursive polls. Recheck shutdown and use the common
  budget, scope and Begin path. Abort consumes the same right without polling.
  Timers, batches, helper delivery and the competing wake-slot policy stay queued.
- Start the next 4 ms inspection **before** sampling. A movable enqueue,
  including a steal or visible requeue, shortens it to at most 700 µs before
  user code. Retry while work remains, even if a searcher took the last hint.
  Serialize producers with rest through alarm delivery; recheck the earliest
  scan and assisted timer inside the alarm update. Without movable alarms,
  interrupt the wait. Rest after 50 ms quiet and a second check of sleep,
  turns and queues. Two unchanged observations still enable callback help.

## Decision fixed before CI

Use [paired rules](price-of-help.md#rules-fixed-before-timing) separately on
Ubuntu 24.04 x64 and ARM64, stable 1.101.0. Three hosts each, two server and
two client CPUs, five rotating paired rounds, 500 ms warmup, 10 s paced windows.
Keep raw `lookout.csv`, revisions, environment, failures and every host.
Report CPU µs/reply, replies/s, p50/p99/p99.9, ratios to both references and
control. Discard failed, incomplete, zero-reply or unequal-load rounds and
singles with p99 launch lag >100 µs. Require ≥3 valid matched rounds per host;
median paired ratios per host then median across hosts. Missing data, failed
checks or duplicate/control outside [0.97,1.03] on any host: inconclusive.
Idle after one echo: compare absolute CPU ms/s, duplicate gap ≤0.1, no periodic
scans after settling. No-helper is traffic and idle only, never service.

Reject unless CPU drops **more than 3%** against control on both 5k singles
(64 and 1,000 connections) on both architectures. Require no p99 regression,
no extra idle CPU >0.1 ms/s and [parity](task-core.md#conditions-for-replacing-the-present-core)
within 3% of the better of Ritsu and Tokio on judged cells, including bursts.
Choose per metric and cell by reference round medians then host medians before
reading prototypes. Include single-20000-64, paced-64 and even-paced.
Require untraced rescue p99 ≤1 ms (500 starts/round); invalidate attribution
unless separate `lookout-counts.md` probes have ≥98% looks and ≤2% calls.
Require socket and timer maxima ≤20 ms in `rescue.txt` on the candidate tip.
That test covers only the tip: rerun on a deadline-only tip before choosing it.
No paid scaling run or adoption from this screen.
