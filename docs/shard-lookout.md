# Per-worker queues with one adaptive lookout: stop at the replay

**Do not build or dispatch the joined prototype yet.** The calibrated ARM64
projection is **546.5 / 368.4 µs** at 8 / 12 workers, **16.5 / 11.4 µs above**
the lane's **530 / 357 µs** ceilings. Even generously crediting the cheaper
clock gives **541.9 / 365.5 µs**. These are model results, not a proof that
shards cannot pass. The uncalibrated balanced model would pass; the difference
is the unexplained spread in the qualifying two-worker shard artifact.

## Rules and criteria fixed before the projection

Evaluate the join in the [busy-tail replay](busy-tail.md) before changing Rust. A worker services its own queue; socket and timer registrations rotate
independently of the accepting worker and never follow a runnable. Only the
adaptive lookout inspects stalled peers. Replace **shared event-role election
and its cross-worker batch placement** with owner delivery, and **worker
patrols of peers** with one adaptive lookout. Do not revive the old shard
lookout's 400 µs scan or copy its auxiliary threads as part of this trial.

The references, metrics and adoption limits are unchanged:
[replacement conditions](task-core.md#conditions-for-replacing-the-present-core)
and [adaptive screen](adaptive-lookout.md#screen-fixed-before-measurement).
The shared `proto-lazy@s1` control must still reproduce the archived ARM64
8- and 12-worker p99 within 10%. Use the exact sharded 1,000-connection, 64-byte
cell when it qualifies; fall back to the sharded 5,000-connection, 64-byte cell
on that architecture for transfer calibration, not for a replacement verdict.
Qualify each historical host separately: three common rounds or more, neither
arm nor duplicate above 90% client peak, both duplicate CPU and p99 within 3%.
Retain unqualified cells as diagnostics only. Reproduce the early two-worker
improvement but do not fit saturated tails. Feed the paired shard/shared CPU
ratio and unaccounted p99 spread into the replay together from the same host;
do not pick the fastest CPU and narrowest tail from different hosts. The
primary projection is the median across eligible ARM64 hosts (the paid
control's architecture); report x64 separately. Open implementation only if
that projection reaches **530 / 357 µs at 8 / 12 workers**, with both shared
controls passing. Show also the idealized raw local-queue replay without the
historical residual, so a miss is not mistaken for an impossibility bound.

Also predict light load, a single acceptor and one stopped worker. Light CPU
is a range from keeping all old overhead to eliminating the entire observed
helper-thread ablation saving, not applying the fixed shared lookout's saving
to a different driver. Ordinary idle workers still service their own sockets;
rescue is not their normal I/O wake source. For a stopped worker, expose quiet
and fast phases and distinguish readiness delivery from eventual task poll.
There are no local host timings in this trial.

## Historical fit and transfer

```sh
python3 -B perf/busy_tail.py --shards
# Optional artifact verification. Only download historical data; no new runs.
gh run download 52362616596 -D paid
for run in 52393059726 52438932340 52453911151; do
  gh run download "$run" -D "shards/$run"
done
python3 -B perf/busy_tail.py paid --shards shards
```

The paid shared control replay gives 753.7 / 536.2 µs, −0.5% / −3.0%
against 757.75 / 552.95 µs, with no dry workers. Re-pairing the early
[52393059726](https://github.com/mkusaka/ritsu/actions/runs/52393059726) data
reproduces shared/reference 1.535–1.735 and shard/reference 0.903–1.074;
all six candidate peaks (0.944–0.996) disqualify those cells. At 1,000
connections only x64 host 3 qualifies (four pairs); ARM64 has 0/0/1 valid
pairs. At 5,000, ARM64 has 2/0/5, with host 3 qualifying and the x64 hosts
all qualifying. The [fixture](../perf/busy-tail-shards.csv) is the paired
summary of runs [52438932340](https://github.com/mkusaka/ritsu/actions/runs/52438932340)
and [52453911151](https://github.com/mkusaka/ritsu/actions/runs/52453911151).
These inputs do not meet a three-host replacement screen.

The model carries over the control's client delay and ±20% poll jitter. It
replaces the role with independent 128-edge owner fetches at busy turn
boundaries (50 µs) or on waking from the owner's queue. Owner delivery pays
0.6 µs per fetch and 0.42 µs per edge, not the shared placement tax; the poll
gets the rest of the budget at roughly 11 edges per busy fetch. Detached
edges become runnable only after delivery. The idle steal takes at most 32
entries and changes only runnable placement. Neither kernel wakeups, cache
misses nor off-CPU times are simulated. Every connection completes during
each sample window; latency samples include only complete exchanges.

Scale the target 4.29 CPU µs/reply by the paired shard/shared CPU ratio
(0.9985 on x64, 0.8950 on ARM64). Fit the two-worker residual as *archived
p99/mean divided by raw replay p99/mean* at the archived candidate CPU
budget and connection count: 1.175 on x64 and 1.110 on ARM64. Apply that
one factor to the target raw p99. It summarizes missing dispersion; it does
not assign it to a syscall, client or worker. As a sensitivity, credit 6 µs
for each old 400 µs watch return eliminated, accounting for old and new
reply rates and 100 remaining looks/s. This uses the old light ablation's
order of magnitude, not a measured per-return cost or proof of additivity.

| Target cells (1,000 × 64 B) | Balanced/raw p99, 8 / 12 | With residual | Also credit slower clock |
| --- | ---: | ---: | ---: |
| ARM64, transfer from 5,000 | 492.3 / 331.9 µs | **546.5 / 368.4 µs** | 541.9 / 365.5 µs |
| x64, transfer from 1,000 using the same target CPU budget | 548.9 / 368.4 µs | 644.8 / 432.8 µs | 639.8 / 429.4 µs |

The x64 projections using 5,000 for calibration also miss (561–654 / 377–439
µs). The relative residual need not survive scaling: ARM64 would meet both
limits at about 1.075, versus 1.110 fitted. That possibility, the lone
eligible ARM64 host at 5,000, unknown client and worker delays, and the
in-sample shared fit limit confidence. Do not choose a new residual from
these target ceilings. Reopen with qualified multi-host 1,000-connection
shard data or same-depth request traces showing that the residual drops
at scale. The [request-linked trace criteria](busy-tail.md#what-would-change-the-decision)
apply here too.

## Other predictions, not adoption evidence

| ARM64 stress load | 8 workers | 12 workers |
| --- | ---: | ---: |
| Single acceptor starts all 1,000 tasks on worker zero | 492.2 µs p99 | 332.0 µs p99 |
| Worker zero repeatedly stops for 2 ms every 10 ms | 493.6 µs p99 | 332.4 µs p99 |
| Worker zero stops for the rest of the window | 2,004 µs p99; worst rescued edge 10.77 ms | 1,039 µs p99; worst rescued edge 10.66 ms |

Those rows are raw stress runs, not corrected busy projections. A single
acceptor does not put all sockets on one shard: rotation keeps the steady
state balanced after startup steals. It does not bound the startup burst.
A 2 ms stop can disappear almost entirely at process p99 while losing
throughput and delaying the affected shard. A lasting stop first waits for a
slow sample and, if its turn changed, a 1 ms confirmation. The modeled
lookout offers a bounded set of ready candidates even to busy peers; no cost
for a contested offer, missed scheduling opportunity or blocked callback
is charged. The native 20 ms target is for socket/timer notification, not
request p99. The replay has no timer, stale event, retirement or shutdown
proof and cannot certify the all-stopped deadline. The existing shared gate
cannot simply be reused: its all-awake rescue requires the *whole* turn
vector to match, whereas the join needs to recognize one stopped shard among
busy workers. A later prototype must verify that cut as well as sleep/rearm,
registration identity through movement and re-registration, delivery rights,
timers, callback isolation and shutdown. The [adaptive screen](adaptive-lookout.md)
is only evidence about the shared control.

At 5,000 singles/s, one launch every 200 µs leaves ample ordinary owner
service time between arrivals. The diagnostic latency anchors are about
39/37 µs (x64/ARM64) for 64 connections and 37/39 µs for 1,000 connections,
conditional on the two-worker owner-wake path carrying over to 8 or 12
workers. These are not qualified latency comparisons. CPU per reply relative
to the better reference ranges from **1.085–1.316 / 1.001–1.092** at 64
connections to **1.036–1.257 / 0.987–1.077** at 1,000. The low end gives
away the helper ablation's 18.3% (x64) or 8.7% (ARM64, unqualified) minus
100 active looks/s; the high end saves nothing. A settled idle second should
have no ongoing looks, but rearm traffic is not charged in the optimistic
end. The fixed shared lookout's 29–31% saving does not compose with the
shard ablation. Keep light CPU parity open, not inferred from count ratios.

## Handoff: no dispatch on this result

If reconfirming the existing shared controls, these are the free screens.
Verify `LONG_RUNNER` and `ARM_RUNNER` are unset or resolve to free hosted
runners before dispatching. Keep x64 and ARM64 separate; require the
[adaptive validity and service checks](adaptive-lookout.md#screen-fixed-before-measurement),
paired eight rounds on each of three hosts, at least three valid rounds per
host, duplicates within 3% and closed client peak ≤90%. A closed result
without client peak is diagnostic. Watch CPU/reply, p99, p99.9 and throughput;
report each host, not just the middle. These commands do **not** compare a
joined variant.

```sh
ref=exp/own-queues-adaptive  # published by the integrator if needed
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run prototype.yml --ref "$ref" -f runner="$runner" \
    -f groups='["any"]' -f hosts='[1,2,3]' -f rounds=8 -f workers=2 -f window=10000 -f checks=true \
    -f runtimes='ritsu,tokio,proto-lazy,proto-lazy@h32,proto-lazy-adaptive' \
    -f only='^(single-5000(-64)?|single-20000(-64)?|even-paced|paced-64|closed-(64|1000|5000)-64|one-worker-closed|busy-worker|blocked-worker(-first|-series)?)$'
done
```

The exact paid *reference* command for the existing 8/12-worker `spread`
gate is below, for the owner only after a credible reopening. It exercises
shared arms, not a joined variant; no paid joined command is executable
until a verified implementation is wired into that gate. No workflow was
dispatched, and the archived control suffices for this decision.

```sh
gh workflow run multicore.yml --ref "$ref" -f work=spread -f machines=arm64 \
  -f commit=dad096e5a80051d092e963ebdf0385f10bc218af1a320bce2f3a5c1369e48d17
```
