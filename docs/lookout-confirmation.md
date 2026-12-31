# Earlier confirmation during a lookout hold

**Screen the opt-in clock; do not change the default.** Predict series p99
1.05–1.34 ms across six host medians, down about 1.10 ms, with no change to
cold or no-find waits. Two ARM64 rounds per queue policy still project above
1.5 ms. These are estimates, not new timings.

## Screen fixed before the trial

Test a 150 µs second sample only for a changed turn with movable work during a funded hold. Also advance the first held sample after a find or rearm to 750 µs: the ARM64 host tails below rule out changing just the second interval. Keep the existing offer, rest, all-awake rescue, retry and hold limits. No new worker state or API. Against unchanged shared adaptive (hold 8), require **series child-start p99 ≤1.5 ms** and ≤2× `proto-lazy`, **first p99 ≤12 ms**, light CPU/reply ≤1.03×, no increase in looks/reply or false calls at 100 µs, and zero looks in settled idle. Repeat separately with own queues at the same hold as their control. Do not substitute socket p99 for child starts or combine queue variants.

Use the [adaptive screen](adaptive-lookout.md#screen-fixed-before-measurement) for workloads, pairing, attribution, ordinary traffic and service gates: stable 1.101.0, three hosts each on Linux x64 and ARM64, two workers, eight rotated rounds, 500 starts (50 ms pause, discarded seed then eight gaps cycling 0–6 ms; isolated starts use the current 125 ms pause and phase sweep). Report p50/p99/p99.9, median paired ratios and range, flag any host breach before adoption. Require ≥3 complete valid pairs per host, duplicate CPU within 3%, rate within 1%, launch lag p99 ≤100 µs for singles. Check counters separately including worker and lookout looks and finds on both 5k singles, mixed and busy. Compare 100 µs queued polls with and without a seeded hold; count offers for short turns, not unrelated event calls. Missing or invalid data is inconclusive. No local timing. A prediction is not a pass.

## Integrated candidate comparison

Use the replacement dispatch list. It pairs each current layout with the
same layout at `ae5e709d`, the first parent of the earlier-confirmation
merge, with the same 100-look hold and CPU-shortage settings. `proto-lazy`
is the fixed worker-patrol reference; the predecessor is the control for
attributing changes to confirmation. Compare each layout separately.

The replacement judge requires series p99 at most 1.5 ms and at most twice
the fixed-patrol and predecessor p99 by same-round ratios, and first p99
at most 12 ms. Require three qualified hosts per architecture and three
common rounds per host from the eight scheduled rounds, with separate
call/patrol attribution. For the guardrail row, also require matched
single-arrival CPU within 3% of the predecessor, and record the reviewed
`confirmation-counts` gate for looks/reply, false calls and settled idle.
Keep the raw counter artifacts separate from uninstrumented timing. The
free screen is not evidence for the 8+ worker owned layout at scale.

## Why the clocks differ

[Probe](../perf/baseline/src/bin/probe.rs), [worker](../crates/ritsu-core-proto/src/runtime.rs),
[duty](../crates/ritsu-core-proto/src/duty.rs), [lookout](../crates/ritsu-core-proto/src/runtime/lookout.rs).
The parent spawns a singleton **inside** a poll and waits on a channel. It is
not a pile of two or work left behind when the poll began. `proto-lazy`'s
idle watcher can steal it on the first patrol (`stuck || idle`). The patrol
limit is an existing absolute `own.patrol`, not a new 1 ms delay from spawn.
Two quiet samples can suspend the watcher; first departure wakes it with a
limit often already due. Four of seven gaps are 3–6 ms. This phase alignment
explains a very short median and a tail near one tick, unlike the isolated
phase sweep. There is no trace identifying the exact timer phase per child.

Adaptive parks the sleeper without that limit. The timer ends the gap, not
the child's wait. Within a hold the lookout commonly starts a fresh timed
wait on departure, sees a changed turn with movable work, then needs the
same turn again before an offer. The thief rechecks under lock. The swap
already preserves the previous sample over rest; it predates the new turn.
Changing socket ownership does not deliver the singleton. Counters in the
separate qualification samples attribute 100% to patrols for fixed and 100%
to calls for both adaptive forms, not evidence of the precise wake cost.

### Data and transfer

Stable 1.101.0, `774c1042`, Actions [x64](https://github.com/mkusaka/ritsu/actions/runs/52845460970)
and [ARM64](https://github.com/mkusaka/ritsu/actions/runs/52845447895). From
each `baseline-any-N/any.csv` take the median of eight `blocked-worker-series`
rounds per runtime and metric. A = `proto-lazy-adaptive` (8), C =
`proto-lazy-shards` (100). All entries are p50/p99 in µs, rounded.

| Host | Fixed | A observed | A predicted | C observed | C predicted |
| --- | ---: | ---: | ---: | ---: | ---: |
| x64 1 | 71/1063 | 2151/2189 | 1051/1089 | 2153/2220 | 1053/1120 |
| x64 2 | 67/1053 | 2136/2150 | 1036/1050 | 2136/2151 | 1036/1051 |
| x64 3 | 70/1053 | 2142/2159 | 1042/1059 | 2143/2160 | 1043/1060 |
| ARM64 1 | 108/1090 | 2221/2379 | 1121/1279 | 2227/2430 | 1127/1330 |
| ARM64 2 | 105/1088 | 2215/2402 | 1115/1302 | 2220/2344 | 1120/1244 |
| ARM64 3 | 107/1088 | 2221/2439 | 1121/1339 | 2226/2410 | 1126/1310 |

Subtract 2,000 µs of nominal waits and add 900, holding the rest of each
round percentile fixed. This assumes the predominant near-full waits shift
together, not that percentiles add. Worst round projections A/C: 1,812/1,770
µs; ARM64 A p99.9 host medians before the change reach 3,939 µs. Timer
slack, callback time and phase can all change. First after 125 ms quiet and
the empty rearm is still a slow phase plus 1 ms: predict the observed
6.12–6.21/11.09–11.19 ms for either adaptive form, versus fixed
0.54–0.57/1.06–1.09. Immediate work on cold rearm can instead take 1+10 ms.

## Alternatives and cost

All keep settled idle at zero and the no-find grid at 100 looks/s (about
0.020/reply at 5k); repeated cold retries still give 2/11 ms. The host-1
`shard-counts.md` singles show 0 finds, A 0.0198–0.0199 and C 0.0199–0.0213
lookout looks/reply, including C retries. Any no-find trace from cold, even
with retries, has `left == 0` and thus exactly the old waits. A normal
100 µs busy poll cannot span two fresh samples; predict 100–182 looks/s
without finds, not counting busy workers' own patrols. The mixed shared
socket cell with no finds stays near 100/s. The [own-queue analysis](https://github.com/mkusaka/ritsu/blob/perf/own-queues-busy/docs/own-busy.md)
reports about 940 looks/s, 460 finds/s on mixed x64. Treating sustained
finds as about half the looks, advancing their successor by 250 µs gives
roughly 1,070/s at the same mix, before retries. No CPU saving assumed.

| Repair, same cold path | Series p50 / p99 estimate (ms) | Held cost or failure |
| --- | --- | --- |
| Preserve the sample across sleep | 2.14–2.23 / 2.15–2.44 | Already done; 1,000/s hot, no extra calls |
| 150 µs confirmation alone | 1.29–1.38 / 1.30–1.59 | About 940/s on mixed C without changed-turn retries; misses ARM64 |
| Every held tick 500 µs | 1.14–1.23 / 1.15–1.44 if still hot | 2,000/s hot, around 1,880/s mixed C if continuously held; eight ticks cover only 4 ms, doubling the count changes the budget |
| Check turn age ≥150 µs at first look | 1.14–1.23 / 1.15–1.44 if already old | No new looks, but no such timestamp: `turns` is a wrapping number, clock reads can be 32 turns apart, and an old turn can have a new child. Publishing a coherent timestamp costs worker work and alters the rescue evidence |
| Funded 750 + 150 µs | 1.04–1.13 / 1.05–1.34 | 1,333/s for repeated finds; a retry does not refill the hold or pay for itself |

As with [Go 1.24 sysmon and async-io](adaptive-lookout.md), spend more only
after evidence, but a changed turn is not proof of a syscall. The
[credit proof](lookout-budget.md) allows the two advances without increasing
`11 L ≤ 2 T + 9 H F + 9` (T in ms). The accelerated wait starts **after**
the scan and any callback, so they cannot consume the short observation gap.
Only a held sample uses the new intervals; the normal held spacing is still
1 ms. No API, new shared mark, queue change or callback under the gate.

## Try to break it

Run the [virtual replay](../perf/lookout_schedules.rs) with the [schedule
commands](lookout-schedules.md). Its series models instantaneous parking,
integer gaps, two quiet looks before rest, one slack per wait and the same
handoff before and after the gap. The old cuts still check the unadvanced
base schedule. These are offers plus modeled handoff, not measurements.
For holds 8/16/100 the 500-child replay gives p50/p99 of 900/900 µs
ideally, 1,040/1,040 at 60 µs excess per wait and 20 µs handoff,
1,120/1,120 at 85/50, 1,340/1,340 at 180/80 and **1,580/1,580** at
300/80. Constant costs do not model jitter; use the host table for the
spread. From cold, the inclusive first virtual second gives 100 looks on
5,000 no-find replies or 181 on incessant retries (the last slow look is
at 1,000 ms), exactly the original grid.

* For a child visible throughout a short poll and a funded sample at ages
  0–999 µs, a 100 µs poll gives **0/1,000** potential false offers for all
  options. At 151/250/1,000 µs, a 150 µs gap gives 1/100/850 versus zero
  on the old grid, 0/0/500 at 500 µs. This is a phase sweep, not a rate;
  synchronized starts just before each look can all trigger. Preemption can
  make 100 µs of CPU much longer in wall time. Count actual finds in
  `busy-worker` separately from unrelated role handoffs.
* A 32-worker sample reads 32 turns, up to 42,667/s at repeated 750 µs
  finds before checking hints. Many owners can request help on one scan;
  one sleeper cannot guarantee service to 31. With one CPU, throttling or
  coalesced Linux waits, another thread may not run. At 300 µs excess per
  wait plus 80 µs handoff even the nominal pair exceeds 1.5 ms.
* All blocked (including a sole worker): no thief. Preserve changed then
  equal all-awake samples and the first-sample I/O exclusion. A wake is not
  a poll. The pre-existing short-rest cold 20 ms risk remains. Own queues
  need a separate integration, including their event-rescue accounting; this
  checkout proves the shared code, not that integration.
* A saved unit cannot extend a hold. With no rest or work, a funded hold of
  eight can expire at 7.75 ms rather than 8; near demotion, after repeated
  changed turns, or after a depleted reserve, expect longer waits. A 15 ms
  active series is still outside the promise. Keep the [gap tests](lookout-hold.md).
  Promotions require paired CI, not this replay.
