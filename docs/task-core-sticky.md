# Does moving a connection explain the ARM64 burst miss?

**Keep the present core.** Moving a connection between physical cores had a
measurable cost, but avoiding most moves did not recover the ARM64 burst
budget. [Neither trial qualifies](#what-the-result-means-for-the-owner).
The runtime and limits are unchanged.

## Before the control

At `744885b6` the shared candidate still calls immediately. In the
[earlier attribution](https://github.com/mkusaka/ritsu/blob/0b61fab5/docs/task-core-arm-burst.md)
the median paired excess was 3,071 cycles/reply on ARM64, despite fewer
instructions. A steal and a different worker at the next poll are different
observations (about 0.38 and 0.50/reply). Removing the haul allocation or
capping one steal did not materially reduce either CPU or migrations.

Run the free Prototype workflow on this branch with `groups=[]`, `checks=false`,
`replacement_pilot=sticky-cost`. Keep the six environment receipts, placements,
raw `perf stat` logs and `samples.csv` files. Three Linux runners per ISA,
official Rust 1.101.0. The two server CPUs share no physical core with the
client. Report SMT siblings separately from distinct physical cores.

1. [Impose placement](https://github.com/mkusaka/ritsu/blob/9d2ed6e6/perf/sticky_replay.rs) without changing the work.
   Five 64-byte TCP requests each millisecond on 64 persistent connections,
   in connection order. After the writes, send one start byte to each pinned
   worker. Each poll must read one frame, write one reply and see WouldBlock;
   check every echo and the previous poll worker. Each worker polls 25,000
   times per process. Alternate the worker for every repeat poll (49,936
   changes) versus never (zero). Same task, buffer and socket lifetime, same
   work split in total. No executor, epoll or thief. Compare whole server
   processes including setup and control sockets, not the Python client.
   This is a controlled replica, not a replacement score. Keep at least four
   of five rotated common rounds per host with launch p99 ≤100 µs.
2. [Measure the real cell](https://github.com/mkusaka/ritsu/blob/9d2ed6e6/perf/sticky_home.py) with present, Tokio and
   unchanged candidate, three rotated 10 s timing rounds after 500 ms warmup.
   Use `small_load_ok`, 50,000 checked replies, at least 75% close sends and
   launch p99 ≤100 µs. Count separately, without warmup for whole-process
   PMU, and with snapshots for scheduler counts. Use only fully scheduled
   counters. Arm PMUv3 [events 0x03 and 0x17](https://github.com/torvalds/linux/blob/v6.12/include/linux/perf/arm_pmuv3.h)
   are L1D and L2D refills, not evidence of a particular interconnect path.
   Do not treat absent events as zeros or use instrumented times to rank products.

Take medians over common rounds within each host, pair there, then report
median and range across hosts. Predict positive ARM64 cycle and refill deltas
for alternating placement. Require a consistent cost direction on all three
hosts and at least 1,536 extra cycles per change at the median to pursue it
as material (a quarter of 3,071 at 0.5 changes/reply). About 4,200 would be
needed to erase a 2,100-cycle overrun by placement alone. These are scale
checks, not a linear model of the scheduler. Without cycles, compare CPU at
0.46 and 1.26 µs/change respectively using the earlier 0.922 µs gap and
roughly 10 µs baseline. Disagreement or insufficient pairs leaves attribution
open. The real intervention still has to recover its own cost.

## What to borrow

- [Go 1.24.3](https://github.com/golang/go/blob/go1.24.3/src/runtime/proc.go#L6934-L6969)
  can delay stealing `runnext` from a running P by 3 µs when the queue is
  empty. [Tokio 1.55.0](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/worker.rs.html)
  keeps the latest local wake out of the stealable queue, displaces its
  predecessor, and limits consecutive LIFO use. Its [steal](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/queue.rs.html)
  takes about half. Neither private storage across arbitrary Rust callbacks
  nor sleep with the victim lock is acceptable here.
- [OpenCilk 2.1](https://github.com/OpenCilk/cheetah/blob/opencilk/v2.1/runtime/scheduler.c)
  makes the parent available to a thief while executing the child (work
  first); exposing the child and continuing the parent (help first) would
  put dispatch work on the spawning path. Socket readiness is not a fork/join
  tree. Charging every single wake for sharing is a measurable risk.
- [Folly v2025.06.16.00](https://github.com/facebook/folly/blob/v2025.06.16.00/folly/executors/CPUThreadPoolExecutor.cpp)
  can use a LIFO semaphore on a common task queue; choosing a recent sleeper
  is not choosing the previous poll worker. [Seastar 25.05](https://github.com/scylladb/seastar/blob/seastar-25.05.0/include/seastar/core/smp.hh#L358)
  uses explicit cross-shard submission and [local task queues](https://github.com/scylladb/seastar/blob/seastar-25.05.0/src/core/reactor.cc#L2612).
  That preserves locality but would give up automatic help. [Linux v6.12](https://github.com/torvalds/linux/blob/v6.12/kernel/sched/fair.c#L7345-L7448)
  compares waking and previous CPUs using idle and load signals. Our workers
  are not CPUs, and a short queue says nothing about the current poll's end.

Keep the [publication, patrol and rescue cuts](core-park-proof.md) and the
observation premises (`proof/link-premises`, `aade39b8`, `docs/observation-assumptions.md`)
separate. In particular, the adaptive build has no limited worker watcher.
[0438](task-core-prototype.md#the-look-before-a-sleep) lost immediate help
and reached 7.1–7.4 ms; 0439 repaired a deadline moved by naps. A locality
hint must not certify emptiness, suppress the last offer or move that deadline.

## Control readout

[Run 53207724339](https://github.com/mkusaka/ritsu/actions/runs/53207724339)
checked out `27f1ef98` on all six hosts. The direction holds, but the size
misses the prediction. These are changes per forced worker switch, i.e.
the difference of host medians of totals divided by 49,936. CPU is in µs.
The final columns are ratios of the real servers' CPU per reply to present.

| Server CPUs | Replay pairs | Δ cycles | Δ L1D refills | Δ CPU | Product rounds | Candidate | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| N2 cores 1 | 4 | +2,287 | +7.22 | +0.873 | 3 | 1.068 | 0.998 |
| V3 cores 2 | 5 | +281 | +5.53 | +0.069 | 2 | 1.191 | 1.125 |
| N2 cores 3 | 5 | +1,461 | +10.81 | +0.514 | 3 | 1.122 | 1.065 |
| EPYC 9V74 siblings 1 | 5 | — | — | +0.014 | 3 | 1.004 | 1.020 |
| EPYC 7763 siblings 2 | 4 | — | — | +0.122 | 3 | 1.036 | 1.044 |
| EPYC 7763 siblings 3 | 5 | — | — | +0.081 | 3 | 1.033 | 1.020 |

Two replay pairs lost to client lag (422 and 289 µs). ARM64 host 2's job
failed on one invalid present timing; retain the two common rounds, not
three. Only V3 returned L2D counts (+14.38 refills/change). The x86 guests
returned no hardware counts. The ARM64 median +1,461 cycles is below 1,536;
the CPU fallback is **not** a second chance when cycles are available. Even
at 0.51 changes per reply that suggests only about 750 cycles at this scale.
The controlled replica changed executed instructions too (+131/change at
the median), despite fixed application calls. No cache-to-cache path or
precise fraction of the product gap is identified.

On real ARM64 servers, candidate minus present was +32.05 L1D refills
(+23.41 to +38.02), −1,435 instructions and +1,560 cycles per reply
(+261 to +2,542). The candidate changed workers 0.515 times and stole
0.321 tasks per reply. Even the largest forced-switch refill delta is
smaller than the smallest real excess. Moving the connection costs something,
but do not pursue affinity alone as a sufficient explanation. The difference
between the ISAs also includes SMT placement.

## One combined trial, before timing

Try a [direct return](https://github.com/mkusaka/ritsu/blob/398a3656/perf/sticky-direct.patch) instead of paying both
the local enqueue and a later steal. Record the worker before polling.
Only for movable wakes on the shared default placement, with work already
queued here, try the previous worker if different, with fewer than four
queued and no local pinned backlog. The threshold chooses **where**, not
whether to publish, offer or help. The first arrival on an empty queue stays
local to avoid an extra wake on singles. All other ordinary steals, leveling,
patrol and lookout rules remain. A foreign push pays `give` → `tell` after
unlock, including `behind` on a busy peer; refusal redistributes the same
runnable. Relaxed hints can be stale but cannot authorize a poll or clear an
offer. No new setting. Risk: competing locks, immediate theft back and a
remote wake for work that would have stayed on the collecting worker.

The patch is only applied for the trial builds. With the patch applied the
native `a_started_task_leaves_a_blocked_worker` test and the push and delivery
source checks in `scripts/duty-proof.py` passed. The [queue, publication and
help proofs](core-park-proof.md) use unchanged bodies and assumptions; that
is not a proof of the new choice, native service or a time limit. The
unmodified branch's checks do not verify a patch file as production code.

Predict ARM64 `burst-5000-64` ≤0.22 steals and ≤0.32 changed poll workers per
reply and ≥500 fewer cycles/reply than unchanged, from saving transfers and
some cold polls together. Expect held p99 ≤2.3 ms on one CPU and under half
quota. A smaller gain is not a pass: require both bursts and singles CPU
≤1.03× both controls, singles p99 ≤1.10× present, depth CPU and p99 ≤1.03×
and rate ≥0.98× both controls. No lost task and every held p99 ≤3 ms.

Use `replacement_pilot=sticky-direct`, other dispatch inputs as above.
Five rotated 10 s rounds on three hosts per ISA against present, Tokio and
`744885b6` unchanged. Require four valid common rounds per host, then take
the median of host ratios. Use both 64- and 1,000-connection light cells,
plus `depth_sample` and `depth_ok` at one worker (83/125) and two (166/250).
Invalid depth does not pass. Compare separate scheduler and PMU captures
in three rotated rounds. For each prototype run 200 blocks per held probe,
with a watch-disabled plant (median ≥25 ms) and require actual throttling for
half quota. This can reject a design, not qualify a replacement.

## Reject the split without a local offer

[Run 53210956105](https://github.com/mkusaka/ritsu/actions/runs/53210956105)
at `398a3656` stopped before timing on four hosts in `blocking_wakers`.
The wrapper captured stdout without printing the failing case. With the
patch applied, run the following on stable (repeat for different orders):

```sh
cargo +stable test --locked -p ritsu-core-proto --features replacement-candidate \
  --test blocking_wakers a_waker_that_blocks_holds_no_task_that_it_has_woken -- --exact --nocapture
```

Locally the second run failed with `the tasks waited for the waker` when
`watch(None)` removed the fallback. A callback wakes A locally and sends B
back to its previous worker. B runs. A is alone on the caller's queue, so
`grown` never offered it. The callback then waits for A before it returns.
No timer or queue transfer proof implies that A is visible. This is a defect
of the fixture, not of the unchanged candidate. The two hosts that ran are
not a pilot verdict. ARM64 host 3 went from 0.385 to 0.161 steals and 0.507
to 0.373 changes/reply but added 167 cycles/reply, with CPU 1.098× present,
held p99 ≤1.974 ms. x86 host 1 had 0.123 steals, 0.307 changes and 1.006×
present, held ≤1.979 ms. An x86 `burst-5000` round lost to lag (105.7 µs).
Do not retry an unsafe design just to fill the remaining hosts.

## Second design: offer both sides

[The corrected fixture](https://github.com/mkusaka/ritsu/blob/9d2ed6e6/perf/sticky-direct.patch) reads the local movable
count under its own lock, releases that lock before the remote `give`, then
publishes `behind` for the local queue before returning even if the peer
refuses. Thus the first wake is advertised even if the second goes elsewhere.
The foreign task still goes through the checked tell or returns in hand to
redistribute. No new hand across user code, no suppression of help, no
change to the empty observation, search, patrol or lookout. The hint about
the remote queue is still only a choice of destination. The failing test
passed locally with both watches and the push and delivery source checks
passed again. Test output now goes directly to the job log.

Before running: the extra local lock and offer can erase the saving. Predict
≤0.25 steals and ≤0.40 changed workers per reply, a change of −300 to +600
cycles/reply on ARM64 versus unchanged and ≤2.3 ms held p99. Repeat the
same six-host pilot, comparisons and limits. Reject on any help failure;
stop if a substantial drop in steals still leaves the ARM64 miss.

## Fewer moves, almost the same CPU

[Run 53217428498](https://github.com/mkusaka/ritsu/actions/runs/53217428498)
at `1ec7031d`, all six receipts matched. The 11 blocking-waker and 23 runtime
tests passed before timing on every host. Four jobs passed. Two x86 jobs
failed on invalid light rounds: one present `single-5000` sample and four
late launches (100.1–118.0 µs). Keep the valid common rounds, not an
unpaired substitute. In each artifact's `samples.csv`, `proto-candidate`
is the trial and `proto-candidate+744885b6` is unchanged. Intersect round
numbers across all arms for each cell and tool, requiring `valid=1` for
every depth row. Divide counts by replies, not timings. Take each arm's
median within that set, then ratios or differences on that host, then the
median across qualified hosts. The predeclared three hosts are necessary
for a verdict; two-host entries below are descriptive only.

`burst-5000-64`, server CPU µs/reply, uninstrumented:

| Host | Rounds | Present | Tokio | Unchanged | Trial |
| --- | ---: | ---: | ---: | ---: | ---: |
| ARM64 V3 1 | 5 | 6.117 | 6.737 | 7.162 | 7.055 |
| ARM64 V3 2 | 5 | 6.015 | 6.721 | 7.140 | 7.093 |
| ARM64 N2 3 | 5 | 10.956 | 11.719 | 12.211 | 12.203 |
| x86-64 EPYC 7763 | 5 | 17.617 | 18.274 | 18.480 | 18.395 |
| x86-64 EPYC 9V74 | 5 | 13.201 | 13.260 | 13.235 | 13.249 |
| x86-64 EPYC 9V45 | 4 | 12.177 | 12.120 | 12.140 | 11.906 |

ARM64 trial/present **1.153** (1.114–1.179), trial/Tokio **1.047**
(1.041–1.055), trial/unchanged **0.994** (0.985–0.999). Tokio/present
**1.101** (1.070–1.117); unchanged/present **1.171**. On x86 siblings the
same ratios were 1.004, 0.999, 0.995, 1.005 and 1.003. No claim about
x86 physical-core pairs. The ARM64 burst miss survives on every host.

| Separate burst captures, per reply | ARM64 unchanged → trial | x86-64 unchanged → trial |
| --- | ---: | ---: |
| Stolen tasks | 0.245 → 0.035 | 0.398 → 0.151 |
| Previous poll worker changed | 0.569 → 0.116 | 0.445 → 0.320 |
| Spare calls (not all remote tells) | 0.204 → 0.043 | 0.203 → 0.078 |
| Queue locks counted as `locks` | 4.667 → 4.270 | 5.011 → 4.607 |

Three rounds per tool and arm. ARM64 paired deltas: **+245 cycles**
(−73 to +965), −113 instructions and −3.07 L1D refills per reply; L2D
+0.89 on the two V3 hosts. The N2 missed the cycle prediction. No hardware
counts on x86. PMU whole-process cycles and untraced window CPU are not
measurements of the same executions. An avoided steal can become a remote
push and tell. The intervention did not hold queue and wake costs constant;
it refutes the proposed remedy, not every cost of connection movement.

| Cell | Hosts | CPU vs present / Tokio | Single p99 vs present |
| --- | ---: | ---: | ---: |
| ARM64 burst 1,000 | 3 | 1.108 / 1.045 | — |
| ARM64 single 1,000 | 3 | 0.927 / 0.993 | 0.985 |
| ARM64 single 64 | 3 | 0.939 / 1.003 | 1.004 |
| x86-64 burst 1,000 | 2 | 0.996 / 0.998 | — |
| x86-64 single 1,000 | 3 | 0.937 / 0.995 | 0.878 |
| x86-64 single 64 | 3 | 0.942 / 0.999 | 1.000 |

The 1,000-connection single p99 reached 1.121 and 1.106 on individual
ARM64 and x86 hosts. No lost short tasks in either held probe; maximum
trial held p99 was **1.997 ms** on one CPU and **1.858 ms** at half quota,
with actual throttling. The disabled-watch plants held for at least 46.99 ms
at the median. These are observations, not a time guarantee.

| Depth, connections | Hosts | CPU vs present / Tokio | p99 vs present / Tokio | Rate vs present / Tokio |
| --- | ---: | ---: | ---: | ---: |
| ARM64 one worker, 83 | 3 | 0.903 / 1.008 | 0.923 / 1.000 | 1.107 / 0.992 |
| ARM64 one worker, 125 | 3 | 0.909 / 1.026 | 0.925 / 1.006 | 1.100 / **0.975** |
| ARM64 two workers, 166 | 2 | 0.975 / 1.054 | 1.678 / 1.281 | 1.025 / 0.949 |
| x86-64 one worker, 83 | 3 | 0.910 / 0.993 | 0.941 / 0.978 | 1.098 / 1.007 |
| x86-64 one worker, 125 | 3 | 0.917 / 0.994 | 0.900 / 0.975 | 1.090 / 1.006 |

At 125 on ARM64, rate missed 0.98× Tokio even though it was 1.000×
unchanged; one worker cannot return work to a peer. **No two-worker verdict.**
The client busy limit excluded every x86 two-worker round and left ARM64
with 4/5/0 common rounds at 166 and 0/2/0 at 250. Do not relax calibration
or infer successful load sharing from one worker. The ARM64 burst result
already meets the stop rule. Reject the second design; no third trial.

## What the result means for the owner

Five small requests arriving together each millisecond on 64 long-lived
TCP connections model a short synchronized fan-out, for example periodic
polling or a batch released by a gateway. The paced client requires at
least 75% of gaps below 25 µs. With almost no application work, dispatch,
wake and socket costs matter. This is not five evenly spaced requests,
a busy service with expensive handlers, TLS, or a network with real RTT.
A client and server on loopback also do not isolate NIC or interrupt costs.

At 5,000/s the trial's extra 0.94–1.25 µs/reply on ARM64 used about
4.7–6.2 ms of CPU each second. Small for one lightly loaded instance, but
real across many such services. Ignoring the cell would give up the user's
CPU-efficiency protection for short clustered traffic. Conversely, pinning
keeps that locality but a connection behind a blocked poll cannot use an
idle peer. The held plant illustrates the risk of losing help, not a timing
of the present core. Neither trade is free.

**Keep 1.03 and do not freeze this candidate.** Neither moving core met it
on these ARM64 hosts, including Tokio with a different stealing policy.
That is evidence against expecting this shared-queue design to get there
by affinity alone, not a lower bound for M:N. A new attempt needs evidence
that it reduces total dispatch and wake cost, including remote publication,
without losing service behind a blocked poll. Count fewer moves only as a
mechanism check. No paid qualification or replacement is recommended.
