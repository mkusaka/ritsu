# Per-worker queues with one adaptive lookout: open for a free screen

**Do not book the paid run.** The [free screen](screen-reading.md#joined-queues-exclusions-and-tails)
([x64 52845460970](https://github.com/mkusaka/ritsu/actions/runs/52845460970),
[ARM64 52845447895](https://github.com/mkusaka/ritsu/actions/runs/52845447895))
did not qualify either depth and missed the series-help limit on both architectures. The
historical ARM64 projection is **546.5 / 368.4 µs** at 8 / 12 workers,
**16.5 / 11.4 µs above** the **530 / 357 µs** ceilings. Even giving credit for
the slower clock gives **541.9 / 365.5 µs**. The misses are about 3%, within
the uncertainty of transfer from one qualified 5,000-connection host. The
shared control stands at 758 / 553 µs. Use the two-worker same-depth screen
below to replace this weak calibration, not to declare 8/12-worker parity.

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
control's architecture); report x64 separately. The initial rule was to stop
implementation on any miss. The owner overruled it because the miss is smaller
than the model uncertainty; the **530 / 357 µs** ceilings remain for the
recalibrated replay before a paid run. Show the idealized raw local-queue
replay without the historical residual, so the miss is not mistaken for an
impossibility bound.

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
| Worker zero repeatedly stops for 2 ms every 10 ms | 527.6 µs p99 | 333.6 µs p99 |
| Worker zero stops for the rest of the window | 2,005 µs p99; worst rescued edge 2.04 ms | 1,042 µs p99; worst rescued edge 9.45 ms |

Those rows are raw stress runs with hold 100 and three sampled clock phases,
not corrected busy projections or worst-phase bounds. A single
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
is only evidence about the shared control. The join uses the [100-look hold](lookout-hold.md)
with bounded confirmation and aged rest; the shared default stays at eight.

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

## Prototype and open obligations

`own-event-queues` enables the explicit `Builder::own_event_queues()` arm.
Both adaptive arms use the same harness binary. Socket registration rotates
independently of accepting worker and follows neither the accepting task nor
its future steals. Timers belong to their registering worker (external
registration rotates); a remote minimum interrupts the owner. Retain the
existing readiness keys and task wake/offer rights. The lookout does a
nonblocking fetch on each individually stalled shard, excluding that owner's
park interval under the existing gate. A changed observer with a live shard
can request one fast confirmation; changing turns cannot keep re-requesting
confirmation every tick with no find. The remainder ages in rest without a
timer. The joined hold is 100, while the same executable's shared control
uses eight. This comparison evaluates the combined change, not ownership
in isolation. The separate hold trial compares the clock without shards.

The light bill loses per-worker peer patrols, separate bell allocations,
role CAS, timer-store scans across workers and batch-placement scratch. A
native descriptor reservation shared by the queues is still needed **on
registration/removal**, not per reply: each kernel queue alone accepts the
same descriptor independently. Ordinary reply CPU still includes owner
queue wait/return, readiness delivery, a park-gate entry and exit, occasional
lookout rearm and normal runnable publication. One modeled find/s costs
190.9 looks/s at hold 100 versus 108.1 at hold 8; the quiet-load CPU
extrapolation above does not charge that rare-find case. Attribute costs with
unpaired count runs, not by subtracting unrelated CPU measurements. On
custom watchers without descriptor identity the runtime cannot check
cross-queue native aliases; callers must not register the same source twice.

Native service, removal, shutdown, movement and idle tests are required
before screening. Joined models and proofs are **open after the free screen**:
park/ring versus rescue and shutdown; serialized delivery and descriptor
publication/removal across the queues; retirement and callbacks, including
handoff after partial startup. Existing shared proofs and models do not
transfer. The clock and native tests do not guarantee OS scheduling,
indefinitely blocking foreign wakers, or retirement of a pinned poll.

## Screen fixed before timing on x64 and ARM64

Use two workers on two CPUs and a separate two-CPU client, official stable
1.101.0, eight rotating rounds on three free hosts per architecture. At
64 bytes, 250 and 166 closed connections approximate 1,000/8 and 1,000/12
connections per worker. Both use the same two-thread closed client. Keep a
round only if all arms and the duplicate have usable counters, every
connection progresses, busiest client is **below 90%**, server uses at
least 1.8 CPU equivalents, and drift and steal limits pass. Require at least
three common rounds per host per depth, with duplicate adaptive CPU, p99 and
throughput within 3% on each host. Missing data gives no verdict. Choose the
best Ritsu/Tokio reference for each metric from host medians before judging
join ratios; take paired medians within each host, then the median across
hosts and report the range. Refuse depth if CPU/reply or p99 exceeds 1.03×
the reference or throughput is below 0.98×. These are two-worker guardrails,
not the large-worker p99 targets.

Light co-primary cells are the 5,000/s singles at 64 and 1,000 connections.
Require CPU/reply ≤1.03× the better reference on both, stable rate (±1%) and
launch p99 ≤100 µs. For ordinary or mixed traffic no CPU/reply or p99 loss
above 3% against the adaptive control and no throughput loss above 2%; report
p99.9 as well. Report both service cells: first p99 ≤12 ms, series p99 ≤2×
`proto-lazy`; require joined zero settled-idle looks and worker patrols, and
all-stopped socket/timer service in the existing native 20 ms checks. Record
per-host p99.9, attribution and outliers; repeat any host with a service
breach before judging. The series covers active 0–6 ms gaps, not arbitrary
recurrence or rest. Keep counters out of latency windows. A correctness
failure, unsupported service claim, or failed calibration keeps paid closed.

Verify `LONG_RUNNER` is unset or free before the integrator runs these
commands. `github-arm64` selects the free hosted runner directly, bypassing
`ARM_RUNNER`. No workflow was dispatched in this lane.

```sh
ref=exp/own-queues-adaptive  # published by the integrator
for runner in ubuntu-24.04 github-arm64; do
  gh workflow run prototype.yml --ref "$ref" -f runner="$runner" \
    -f groups='["any"]' -f hosts='[1,2,3]' -f rounds=8 -f workers=2 -f window=10000 -f checks=true \
    -f runtimes='ritsu,tokio,proto-lazy,proto-lazy-adaptive,proto-lazy-adaptive@w2,proto-lazy-shards' \
    -f only='^(closed-(166|250)-64|single-5000(-64)?|even-paced|paced-64|busy-worker|blocked-worker(-first|-series)?)$'
done
```

Once all checks are green, download each architecture's artifacts into its
subdirectory of `free`. Keep each `any.csv` with its `environment.txt`.
Calibration requires hosts 1–3 on both architectures, one checkout revision
across all six artifacts, stable 1.101.0 for the expected host architecture,
and no repeated depth metrics. The joined CPU cost and p99/mean residual
replace the historical fit at the corresponding depth (no second watch
discount). The replay does not substitute the historical fit for missing
or mismatched same-depth data.

```sh
gh run download "$x64_run" -D free/x64
gh run download "$arm64_run" -D free/arm64
python3 -B perf/busy_tail.py paid --shards shards --depth free
```

**Current result:** the free runs did not qualify for recalibration. The
older 546.5/368.4 µs forecast is not a paid-run pass.
Do not dispatch the paid 8/12-worker workflow; a joined paid arm belongs
there only after a passing free screen, recalibration and joined verification.
