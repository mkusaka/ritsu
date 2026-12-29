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

## Dispatch after integration (preserve archive commits)

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run prototype.yml --ref exp/direct-handoff -f runner="$runner" -f groups='["lookout"]' -f only='.*' \
    -f runtimes=ritsu,tokio,proto-lazy+d65a1fdb,proto-lazy+d65a1fdb@h32,proto-lazy+c88214fe,proto-lazy+a52aaa0b \
    -f traffic_control=proto-lazy+0a580979 -f workers=2 -f hosts='[1,2,3]' -f rounds=5 -f window=10000 -f checks=true
done
```

## Counts per reply, not timings

C = 700 µs control, D = deadline only, H = both, in dispatch order. On each
revision, macOS arm64, stable 1.101.0, build the unchanged server with
`cargo +stable build --locked --release --manifest-path perf/baseline/Cargo.toml --bin server --features proto-lazy,proto-counters`.
Run `python3 perf/handoff_counts.py`: two workers, 64 sockets, 64-byte echo,
6,400 checked replies after one per socket. One outstanding at 5k or 20k/s,
five per ms, or 64 per batch without gaps. Offered rates, not achieved rates.
Push includes transfers; locks = shared queue / publisher deadline locks.
Alarm = explicit outer set_alarm calls (interrupt fallback here); wakes =
worker wait returns / outer returns. Switches = server `pti_csw`. H adds
one original clone per poll. Direct is selections per reply.

| Load | Arm | Push | Locks | Scans | Alarm | Wakes | Switches | Direct |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 5k | C | 1 | 6.0055 / 0 | .2313 | 0 | 2.0027 / .2313 | 2.5452 | 0 |
| 5k | D | 1 | 6.0169 / 2 | .2430 | .2428 | 2.0080 / .4858 | 3.0114 | 0 |
| 5k | H | 0 | 5.0134 / 0 | .0448 | 0 | 2.0067 / .0448 | 2.4764 | 1 |
| 20k | C | 1 | 5.9808 / 0 | .0628 | 0 | 1.9903 / .0628 | 2.2148 | 0 |
| 20k | D | 1 | 5.9981 / 2 | .0619 | .0620 | 1.9991 / .1239 | 2.5502 | 0 |
| 20k | H | 0 | 4.9997 / 0 | .0112 | 0 | 1.9998 / .0112 | 2.5939 | 1 |
| Five | C | 1.1087 | 4.9200 / 0 | .2139 | 0 | 1.2731 / .2153 | 1.9994 | 0 |
| Five | D | 1.1172 | 5.1286 / 2.2344 | .1988 | .1989 | 1.3297 / .3977 | 1.6270 | 0 |
| Five | H | .8058 | 4.8152 / 1.6116 | .1697 | .1691 | 1.3414 / .3387 | 1.5650 | .3002 |
| Busy | C | 1.1719 | 4.0392 / 0 | .0130 | 0 | .8634 / .0130 | .7183 | 0 |
| Busy | D | 1.1614 | 4.0211 / 2.2028 | .0127 | .0075 | .8314 / .0202 | .7334 | 0 |
| Busy | H | .8978 | 3.8302 / 1.6491 | .0108 | .0058 | .8911 / .0166 | .8244 | .2677 |

D did not remove fast scans on singles. H skipped every single enqueue but
only 30% of burst callbacks. Its extra locks and interrupts could cost more.
Loom models the task right and alarm recheck; omitting the phase or deadline
recheck fails. Shuttle tests late injection, forwarding, nesting, FIFO, abort
and close (188, 189, 724, 20816008180, 190–199). Neither proves scheduler
progress or OS service; no new executable proof. Roll back to C if rejected.
