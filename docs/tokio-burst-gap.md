# ARM64 burst CPU with two work-sharing runtimes

**Keep the present core.** [Reducing queue visits](#round-five-fewer-visits-still-over-budget)
by about 31% got within the Tokio limit at 64 connections on one ARM64
host, but neither prototype met the present CPU limit at either depth.
At 1,000 both cost more than the unchanged moving base.

On the [moving base](#round-four-where-the-cpu-goes),
user instructions cost more cycles, especially at shared atomic helpers.
Pinning connections saved 18.5% CPU at 64 connections but raised echo p99
24% and left a short pinned task waiting 100 ms at p99. Tokio moves work
just as often. Neither pinning nor accepting a fixed tax for mobility follows.

The [owner queue, idle and waker trial](#serialized-retry-pilot)
cut RMW attempts from **36.62 to 26.97** per reply, below Tokio's 28.10.
Yet ARM64 burst CPU was **1.050× Tokio and 1.115× present**, above both
1.03 limits. Neither start passed both controls on any ARM host. A Xeon
also supplied a repeatable 5.54× single-arrival p99 against present. Keep
portable targeting, immediate rings and the 3 ms help requirement.

Round two had already rejected the five portable edits as a repair. The
starting count was about 41 RMWs, not the predicted 50–80. The edits cut
that to 36 but left burst CPU at 1.044× Tokio. Round three kept those
edits on both candidate builds.

The [original comparison](#paired-results) found a 6.78% CPU gap, mostly
user cycles. Disabling regular help removed the switch excess but left
5.14%. The follow-up compares [operation counts](#operations-by-reply-step),
[equal builds](#equal-arm64-targeting), [sampled functions](#where-user-cycles-land)
and a [portable pilot](#portable-pilot-results).
They use new hosts, not one additive breakdown.

## Round five: fewer visits, still over budget

**Reject B1 and B2.** On one free Neoverse N2, neither met the 1.03×
present limit at either depth. At 1,000 connections **all ten paired
rounds** missed it for each prototype. Taking the largest of the four CPU
ratios per design, B1 is closer: **1.15215×** present at 1,000, **12.21
percentage points** over the limit. It would need another **10.60%** cut
there (`1 − 1.03 / 1.15215`), or a median paired excess of 1.457 µs/reply
above the allowed CPU. B2 needs 10.81%. Even the unmodified base has a
smaller worst miss (10.45 points). No x86-64 or paid pilot after that
rejection; the x86-64 limit is untested. No third trial or limit change.

[Screen 53336067419](https://github.com/mkusaka/ritsu/actions/runs/53336067419)
at `0aa45dda`, `prototype.yml`, `groups=[]`, `checks=false`,
`replacement_pilot=tokio-visits`. Shared base `853ea328`, two workers,
Rust 1.101.0 (`4fe83d837`), Tokio 1.55.0. Server CPUs 0–1 and client
2–3 on different physical cores. [B1](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/visits-b1.patch) skips a
speculative inspection and the unused end-of-patrol check. [B2](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/visits-b2.patch)
also selects a task while depositing a steal. Both patches apply only to
the archived moving prototype. A and A+B were [not repeated](#round-five-before-implementation).

### Paired CPU and echo latency

Each absolute column is the median of ten starts. Each ratio is the median
of **within-round ratios**, not a quotient of the displayed medians. CPU is
`usage_usec / replies` in the server cgroup; summed thread CPU differed by
less than 0.0018 µs/reply. Echo p99 is measured from scheduled arrival.

| Connections | Arm | CPU µs/reply | CPU / present | CPU / Tokio | CPU / moving | p99 µs | p99 / moving |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | Present | 11.211 | 1.0000 | 0.9457 | 0.8814 | 43.00 | 0.9655 |
| 64 | Tokio | 11.888 | 1.0574 | 1.0000 | 0.9281 | 47.35 | 1.0625 |
| 64 | Moving | 12.737 | 1.1345 | 1.0775 | 1.0000 | 44.05 | 1.0000 |
| 64 | B1 | 12.358 | 1.1109 | 1.0561 | 0.9786 | 43.50 | 0.9714 |
| 64 | B2 | 12.065 | 1.0895 | 1.0278 | 0.9563 | 43.25 | 0.9764 |
| 1,000 | Present | 12.137 | 1.0000 | 0.9305 | 0.8889 | 51.20 | 1.0339 |
| 1,000 | Tokio | 13.174 | 1.0747 | 1.0000 | 0.9485 | 55.70 | 1.1128 |
| 1,000 | Moving | 13.860 | 1.1250 | 1.0543 | 1.0000 | 49.50 | 1.0000 |
| 1,000 | B1 | 13.920 | 1.1521 | 1.0485 | 1.0293 | 51.05 | 1.0279 |
| 1,000 | B2 | 13.933 | 1.1548 | 1.0530 | 1.0150 | 50.30 | 0.9971 |

B2's best cell, 64, saved 4.37% against moving (nine of ten starts cheaper)
and cleared Tokio by only 0.22 points. It still missed present by 5.95
points, or 0.654 µs/reply above the limit by paired differences. At 1,000,
only four B2 starts beat moving; B1 beat it in three. The 0.26-point
separation of their worst ratios is not evidence of a reliable ranking.
The single host suffices to stop, not to estimate fleet-wide effects.

### Exclusive queue visits and exact RMW attempts

Three complete counted starts per row, **150,000 replies**. Totals are
integer sums across each window's PC/operation records. `RMW` sums
`swap` through `umin` in [probe order](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/atomic_sites.py), including
failed and weak CAS attempts. It excludes loads, mutex-win and driver-claim
markers, queue markers, control thread, C probes, libc and kernel. These
are dynamic Rust wrapper attempts, not hardware retries. The counted server
uses rebuilt std and LSE for all arms, unlike the portable native timings.
A dash means the moving queue marker does not apply, not zero locking.

| Connections | Arm | RMW total | RMW/reply | Queue visits | Visits/reply |
| ---: | --- | ---: | ---: | ---: | ---: |
| 64 | Present | 7,273,370 | 48.489 | — | — |
| 64 | Tokio | 4,291,429 | 28.610 | — | — |
| 64 | Moving | 6,211,653 | 41.411 | 761,544 | 5.077 |
| 64 | B1 | 5,834,825 | 38.899 | 571,958 | 3.813 |
| 64 | B2 | 5,757,635 | 38.384 | 528,993 | 3.527 |
| 1,000 | Present | 7,303,142 | 48.688 | — | — |
| 1,000 | Tokio | 4,377,236 | 29.182 | — | — |
| 1,000 | Moving | 6,194,168 | 41.294 | 726,955 | 4.846 |
| 1,000 | B1 | 5,778,530 | 38.524 | 545,255 | 3.635 |
| 1,000 | B2 | 5,679,804 | 37.865 | 504,388 | 3.363 |

B1 removed 1.264 / 1.211 visits per reply at 64 / 1,000, above the 0.3
prediction. B2 removed another 0.286 / 0.272. Group each `queue_visit` in
`sites-*.sites` once by the first `runtime.rs` frame outside `Locked::drop`:
`work` is the normal selection visit, `steal` at 1097 or `take_half` is
the victim, `steal` at 1103 or `search` is the destination. All visits
reconcile; `has_work` includes patrol before B1 and the synchronized sleep
check throughout. Do not ascribe the whole change to one call site: the
number of transfers also changed.

| Connections | Arm | `schedule` | `work` | `has_work` | Victim | Destination | `waits_at` |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | Moving | 150,000 | 311,703 | 155,646 | 82,781 | 58,643 | 2,771 |
| 64 | B1 | 150,000 | 187,913 | 102,945 | 76,853 | 52,428 | 1,819 |
| 64 | B2 | 150,000 | 133,101 | 103,557 | 82,480 | 57,259 | 2,596 |
| 1,000 | Moving | 150,000 | 301,226 | 158,197 | 70,700 | 45,634 | 1,198 |
| 1,000 | B1 | 150,000 | 184,326 | 102,559 | 66,890 | 40,714 | 766 |
| 1,000 | B2 | 150,000 | 144,401 | 101,616 | 67,372 | 40,138 | 861 |

Neither cut removed the one locked publication per reply. B2 took out
1.550 / 1.484 visits and 3.027 / 3.429 RMW attempts per reply versus moving,
yet its native CPU advantage disappeared at 1,000. Present was fastest
with the **most** RMW attempts. The totals do not price an operation or
identify its cache-line owner. These counts cannot establish why the two
connection depths responded differently.

### Held work and serial sleep

| Arm | Held p99 ms, two CPUs | One CPU | Half quota | Calls/sleep, three slopes | Median |
| --- | ---: | ---: | ---: | --- | ---: |
| Moving | 2.0003 | 1.9989 | 1.3343 | 2.110, 2.114, 2.106 | 2.110 |
| B1 | 2.0030 | 2.0002 | 1.6521 | 2.098, 2.106, 2.106 | 2.106 |
| B2 | 1.9957 | 1.9882 | 1.7265 | 2.102, 2.104, 2.112 | 2.104 |

No loss in 1,800 blocks. Every half quota throttled and the disabled-help
medians were ≥47.67 ms. All 100 native and 30 counted echo windows had
50,000 sends, replies and latency samples each; worst launch p99 51.1 and
77.6 µs respectively, minimum close-send share 0.798. No exclusions.
The two patches each passed 11 blocking-waker, 14 lookout, 24 runtime and
14 shutdown tests in the shared build. These checks do not establish a
bound under preemption or resolve the alarm-attendance counterexample.

## Round five: before implementation

**Do not rebuild A or A+B.** In [0485](task-core-sticky.md#reject-the-split-without-a-local-offer)
a callback woke X locally and sent Y back to its previous worker. It then
waited for both; nobody saw X. A safe preference must publish every runnable
once, tell a remote destination after releasing its lock, keep *both*
singletons stealable before the next callback, and redistribute a refusal.
A stale preference may never override FIFO, pinned service or eventual
steals. A worker blocked just after selection cannot be the only path to X.
[0486](task-core-sticky.md#fewer-moves-almost-the-same-cpu) did offer both
sides. Changes of worker fell .569 → .116/reply, but CPU was .994× base,
1.153× present and 1.047× Tokio. Candidate 3 already offers singletons
before unknown callbacks. This removes a reason for the old extra local
inspection, not the remote locked push, tell and possible theft back.
Round four found half the sends change workers on **both** moving and
Tokio. Pinning also skips shared queue work and forbids rescue. There is
no material new reason to predict that preference will close the gap.

### Queue visit invariants and breaking schedules

Start from `853ea328`, shared `proto-candidate` with the sleep-floor port,
not this branch's rejected queue. Both trials leave `Duty::sleep`, alarm
coverage, `Turn::transfer`, driver wait, the time checks at the top of each
turn and callback delivery intact. In the [independent audit](https://github.com/mkusaka/ritsu/blob/b911b6e1af0623c03e56f0a6d2cafe755bab6d105298651fce82a6c5a58f0ea2/docs/audit-candidate-3.md#high-a-timer-that-nobody-attends),
the lookout blocks in one waker; the event waiter records the next deadline
and blocks in another. The remaining sleeper has no timed wait. Never use
that lookout as an excuse to skip a work offer, recheck or ring. This is
not a repair or proof of that existing timer case.

1. **B1: prune redundant inspections.** A relaxed empty hint can skip one
   speculative empty pop, never a pending requeue, retirement, or the locked
   check **after** announcing sleep. Force a real shared visit on the next
   opportunity, even with private pinned work, so a stale zero cannot
   starve the FIFO behind repeated peer searches. Drop the ignored final own-queue read of patrol,
   not the patrol or its steals. Any stale positive offer is still checked
   and withdrawn only under the queue lock; it cannot license a park. Break
   it by publishing between a stale zero and the sleep bit. The producer
   sees an awake worker and doesn't ring; using that zero again after arming
   loses the wake. Dropping a pending retirement can also strand shutdown.
2. **B2: B1 plus one destination visit for a successful idle search.**
   The worker has already checked events and looked for a local task on
   this turn. Take the usual half under the victim lock. Release it, append
   under the destination lock and select one by the ordinary pop in that
   same visit. An older destination task must win according to the existing
   FIFO/slot/pinned rules. Before polling, recheck shutdown, end searching
   and advertise every remaining movable task, including a singleton.
   Never run a callback with a batch in hand. Patrol still deposits its
   entire batch: its caller may run a waker next. Break it by polling a
   stolen task before offering the other one, then blocking on that second
   task. Taking directly from the stolen vector can also starve earlier
   arrivals. Require a model that catches missing recheck and missing
   singleton offer, respectively, before timing.

[Tokio `a5f315c9`](https://github.com/tokio-rs/tokio/blob/a5f315c9d0f1b2ab1e382e5db2bcfbf680f964b7/tokio/src/runtime/scheduler/multi_thread/worker.rs)
uses the current worker's LIFO slot or FIFO and injects remote wakes
(`schedule_task`, `schedule_local`); `steal_work` can return one task.
[Go 1.27.3](https://github.com/golang/go/blob/go1.27.3/src/runtime/proc.go)
uses the current P's queue or `runnext` in `ready`/`runqput`, then `wakep`;
a shared time slice relies on preemption against starvation. In
[async-executor 1.14.1](https://docs.rs/crate/async-executor/1.14.1/source/src/lib.rs)
`schedule` pushes globally and notifies; a runner can steal into its local
queue. None justifies a private handoff across an arbitrary Rust callback.
Use only the idea of selecting during transfer, with Ritsu's existing
queue and publication operations.

### Queue visit screen

Predict B1 removes ≥0.3 queue visits per burst reply, B2 removes more on
successful searches. Count exact Rust RMW attempts, including failed CAS,
and queue acquisitions in separate builds. First use one free GitHub ARM64
host to reject misses. Rotate present, Tokio, base, B1 and B2 on both
`burst-5000-64` and `burst-5000` (1,000 connections), same 5,000/s fixed
client and validity checks as round four. Ten 10 s rounds, require ≥8
common rounds per cell, median of paired ratios. Repeat the best viable
arm on free hosts of both architectures before drawing a positive conclusion.
A single host can reject a trial, not qualify it. Stop if neither clears
ARM64 CPU ≤1.03× **both** references at both depths. Also require x86-64
CPU ≤1.01× base, echo p99 ≤1.05× base, held p99 ≤3 ms with no loss,
and ≤2.7 calls per serial 1 ms sleep (median of three 500→1,000 slopes).
No extension of limits or third variant.

[Collector](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/tokio_visits.py): apply [B1](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/visits-b1.patch)
then [B2](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/visits-b2.patch) in a disposable archive only. Set
`BASELINE_RUST=stable` with 1.101.0 and `rust-src` for `python3
perf/tokio_visits.py --check`. The [Shuttle cut](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/visits_shuttle.rs)
uses the archive's `Queue`, `Duty`, token and offer code. With the other
worker racing the sleeper it completed 823 schedules for a direct push and
71,489 for a steal, selection and offer. Reusing the zero after arming and
using `grown` instead of `behind` for the remaining singleton each reached
`work without a ring`. This models the composition, not runtime control
flow, weak memory, bounded service or the audited alarm problem. No change
to the candidate or to the proofs of the unpatched queue operations.

Count before timing: three starts, keep complete five-arm rounds only,
at least one per depth. Use the [intrinsic wrappers](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/atomic_sites.py)
plus a separate marker per `Locked` guard release, including push and
empty visits. No warm sends or close traffic inside the count. Check
all three moving builds for held p99 on two CPUs, one CPU and half quota
(200 blocks each, require actual throttling; 40 disabled-help controls
with median ≥25 ms). Measure native CPU from the unlimited server-only
cgroup, not the counted build. Compare the largest of the four ARM64 CPU
ratios for each design, not the best individual cell.

## Round four: where the CPU goes

[Five GitHub ARM64 hosts](https://github.com/mkusaka/ritsu/actions/runs/53314051854),
four Neoverse N2 and one V3. **The largest repeatable excess is in
user-space synchronization, not instruction volume or an accept thread.**
Against present, the kernel also does more work per instruction despite
fewer calls. Against Tokio, CPU changes per socket and the two main data
syscalls nearly match. Neither the number of times a connection moves nor
the number of atomics explains why the work is expensive.

| Connections | Moving CPU / present | / Tokio | One worker / moving | Pinned / moving | Pinned p99 / moving | Pinned saving, µs/reply |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | 1.113 | 1.063 | 0.683 | 0.815 | 1.242 | 2.064 |
| 1,000 | 1.103 | 1.062 | 0.696 | 0.814 | 1.232 | 2.195 |

Ratios are medians of within-host paired round medians. Savings and the
budgets below use mean paired differences with equal host weights, not a
ratio of medians. Every host missed both 1.03 limits at both depths. Pinning
recovered **173% / 269%** of the mean gaps to present / Tokio at 64, and
**200% / 293%** at 1,000. That is not uniform: at 64 the four N2s saved
17.8–21.0% but the V3 saved only 4.2% and still cost 1.125× present. At
1,000 the V3 saved 8.0%, still 1.037× present. Echo p99 got worse on every
host at both depths. One worker increased paired p99 by 2.7% / 2.5% and
removes the second worker that could help.

**At 64 connections the pinned control was not evenly placed.** It pinned
connections to the worker running `accept`. The 1,000-connection traces were
nearly even and showed the same saving and p99. See the [delayed rescue plan](trials/delayed-rescue.md#plan).

**The help loss is decisive.** In a separate two-worker `probe help`,
only the short child took the same pinned route as the connection. Its
spawning worker then blocked for 50 ms beside a computing peer. Host p99s
were 1.984–2.002 ms moving and **100.119–100.143 ms pinned**, with pinned
medians 50.058–50.067 ms. There were no losses in 1,000 blocks per arm;
disabling regular help on moving gave medians ≥50.057 ms in 40 controls
per host. These are held-child results, not blocked TCP measurements.

### Non-overlapping self samples

Moving minus each reference, **ns per reply**, first / second profile.
Multiply each arm's fraction of all sampled cycles in a group by that
arm's own mean *unprofiled* CPU on the same host and depth, then subtract
and average hosts. The two allocations share the same native denominator.
Negative entries are offsets, not savings available to another edit.

| Self location | 64 vs present | 64 vs Tokio | 1,000 vs present | 1,000 vs Tokio |
| --- | ---: | ---: | ---: | ---: |
| User outlined atomics | +818 / +794 | +492 / +508 | +651 / +716 | +507 / +520 |
| User runtime, fixture, syscall and clock wrappers | −140 / −145 | −27 / −35 | −242 / −238 | −110 / −129 |
| Kernel network and socket path | +270 / +274 | +191 / +92 | +443 / +405 | +211 / +346 |
| Kernel scheduling, futex, timer and event wait | +230 / +214 | +61 / +81 | +130 / +146 | +39 / +1 |
| **Named net / native gap** | **98.6% / 95.1%** | **93.6% / 84.2%** | **89.4% / 93.6%** | **86.5% / 98.8%** |
| Other and unresolved, net | +17 / +58 | +49 / +121 | +116 / +70 | +101 / +9 |
| **Native gap** | **1,196** | **767** | **1,099** | **748** |

The [screen](#round-four-attribution-plan) clears 80% as a **location
estimate**, not a causal decomposition. Profiles increased moving CPU to
1.64× / 1.67× native; PMU counting alone to 1.25× / 1.26×. The allocation
assumes self shares transfer, not that instrumented absolute costs transfer.
At 64 vs Tokio, for example, native user/system accounting gives +323/+444 ns,
while whole-process cycle shares give +402/+365 ns on the first pass.
The split is noisy: the five native user deltas range from −269 to +952 ns.
Do not use the residual to bound the error, sum it with a pinning saving,
or claim 80% of the gap is removable.

- The `__aarch64_*` total is higher on **every host in both captures**.
  At 64 vs Tokio the first pass puts +165 ns at `cas4_acq`, +150 at
  `swp4_rel`, +163 at `cas4_acq_rel` but −230 at `cas8_acq_rel`. The
  [earlier source counts](#operations-by-reply-step) and release IR support
  mutex and readiness paths. `ir-debug.py` finds the acquired mutex CAS at
  `runtime.rs:1061` and two lock sites in `Shared::steal` (288 static asm
  instructions), not a dynamic price for a steal. Shared helper PCs cannot
  identify the caller, contention, or a cache-line owner. In particular
  [removing RMWs](#round-three-counts) didn't remove exclusive entries.
- The network group includes TCP, socket buffers, IP and connection tracking
  (`tcp_rcv_established`, `skb_release_data`, `__nf_conntrack_find_get`).
  The next group includes `finish_task_switch`, `futex_wake`, `ep_poll`
  and timers. Keep IRQ/spin leaves **outside** both groups. A pending
  interrupt can sample at `_raw_spin_unlock_irqrestore` (+264/+275 ns at
  64 vs present); this is not proof of lock contention. Offsetting leaves
  such as `el0_svc` (−156/−140 ns) also remain in the residual.
- The 100 profiles contain 2,905,337 cycle samples, no reported loss,
  ≥10,967 samples per profile, ≤3.50% unresolved by weight and count.
  Of 47,873 unresolved, 27,361 are in vDSO and 20,469 in libc. The
  **whole-process** self rule passes; filtering to user mode alone leaves
  more than 5% unresolved in every profile. No user-only ranking, stack
  inference or calibrated regression assertion follows.

### Untraced measurements

Means per reply except the last column, the mean of window p99s in µs.
CPU is the sum of server thread `schedstat` deltas. An unlimited cgroup
containing only that server supplied user/system µs; total usage agreed
within 0.0022 µs/reply. Switches and migrations come from per-thread
`status` and `sched`. A thread moving CPUs is not a task changing workers.

| Connections | Arm | CPU µs | User | System | Voluntary | Involuntary | CPU migrations | p99 |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | Present | 10.473 | 1.673 | 8.800 | .4542 | .00001 | .00121 | 40.03 |
| 64 | Moving | 11.669 | 2.537 | 9.132 | .4283 | .00013 | .00127 | 41.04 |
| 64 | Tokio | 10.902 | 2.214 | 8.688 | .4084 | .00017 | .00095 | 44.36 |
| 64 | One | 8.021 | 1.436 | 6.585 | .2206 | .00002 | .00076 | 42.46 |
| 64 | Pin | 9.605 | 1.537 | 8.067 | .5993 | .00004 | .00120 | 50.07 |
| 1,000 | Present | 11.582 | 1.830 | 9.752 | .4698 | .00002 | .00122 | 46.15 |
| 1,000 | Moving | 12.681 | 1.919 | 10.762 | .4315 | .00011 | .00132 | 46.74 |
| 1,000 | Tokio | 11.933 | 1.785 | 10.148 | .4112 | .00013 | .00092 | 50.83 |
| 1,000 | One | 8.824 | 1.251 | 7.574 | .2211 | .00003 | .00078 | 47.95 |
| 1,000 | Pin | 10.486 | 1.487 | 8.999 | .5691 | .00005 | .00147 | 55.99 |

**No caller handoff.** In [server.rs](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/baseline/src/bin/server.rs)
present spawns `accept` on worker 0 and distributes connections in turn;
moving and Tokio spawn `accept` on the pool. The main thread waits on
stdin in `commands`, not `block_on(serve)`. Its timed CPU delta was zero
in all 900 echo windows. No acceptance syscall appeared in the trace
windows. The fourth thread is moving's lookout or present's `ritsu-epoll`,
not a connection supervisor. Each took <0.6% of samples on its two-worker
arm; this says nothing about work they induce on workers.

### Wakes, socket placement and calls

`bpftrace` records **actual** `sched_wakeup` targets. Sort by monotonic
ns, join by TID to the next switch-in and follow the run across preemptions
until blocking. Of 1,226,459 wakes, six lacked a unique complete episode.
Service means a successful 64-byte transfer before the next sleep; event
only means positive epoll return without service. A futex return alone
counts as neither. This detects useful echo work, not every useful runtime poll.
Short counts blocking switch-out to wake <50 µs. Wait is total wake-to-run
µs/reply, not CPU; the parenthesis is mean µs/wake. Last columns are the
percent of successive 64-byte sends on a socket changing TID / CPU. Use
entry CPU, require a successful return, include the previous warm send.

| Connections | Arm | Wakes/reply | Service | Event only | Neither | Short | Wait (per wake) | TID % | CPU % |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | Present | .421 | .401 | 0 | .020 | .0008 | 1.78 (4.23) | 0 | 1.3 |
| 64 | Moving | .510 | .488 | .0004 | .022 | .0901 | 1.89 (3.78) | 50.2 | 50.5 |
| 64 | Tokio | .476 | .475 | .0002 | .001 | .0765 | 1.72 (3.69) | 50.1 | 50.1 |
| 64 | One | .220 | .200 | 0 | .020 | .0001 | 1.26 (5.72) | 0 | 2.9 |
| 64 | Pin | .446 | .222 | .204 | .020 | .0747 | 1.52 (3.42) | 0 | 3.5 |
| 1,000 | Present | .421 | .401 | 0 | .020 | .0012 | 1.67 (3.96) | 0 | 14.1 |
| 1,000 | Moving | .485 | .463 | .0003 | .021 | .0645 | 1.75 (3.71) | 50.1 | 50.2 |
| 1,000 | Tokio | .455 | .454 | .0000 | .001 | .0550 | 1.57 (3.50) | 49.7 | 49.1 |
| 1,000 | One | .220 | .200 | 0 | .020 | .0001 | 1.19 (5.43) | 0 | 25.0 |
| 1,000 | Pin | .435 | .215 | .200 | .020 | .0854 | 1.46 (3.35) | 0 | 33.4 |

Syscall entries per reply in the same traces, including failures. One
`mprotect` on moving at 1,000 (0.000003/reply) is the only other kind.
The trace boundaries captured 2,999,491 full sends for 3,000,000 timed
replies; timing counts by launch through drain, tracing by timestamp.

| Connections | Arm | `recvfrom` | `sendto` | `epoll_pwait` | `futex` | `write` | Total |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | Present | 3.000 | 1.000 | .862 | 0 | 0 | 4.861 |
| 64 | Moving | 2.000 | 1.000 | .413 | .577 | .0119 | 4.001 |
| 64 | Tokio | 2.000 | 1.000 | .416 | .559 | .0022 | 3.977 |
| 64 | One | 2.000 | 1.000 | .401 | .020 | 0 | 3.421 |
| 64 | Pin | 2.000 | 1.000 | .526 | .326 | .0003 | 3.852 |
| 1,000 | Present | 2.999 | 1.000 | .867 | 0 | 0 | 4.866 |
| 1,000 | Moving | 2.000 | 1.000 | .416 | .522 | .0137 | 3.951 |
| 1,000 | Tokio | 2.000 | 1.000 | .419 | .511 | .0032 | 3.933 |
| 1,000 | One | 2.000 | 1.000 | .412 | .020 | 0 | 3.432 |
| 1,000 | Pin | 2.000 | 1.000 | .538 | .281 | .0002 | 3.819 |

**More sleeps are only a partial explanation.** Moving costs about .020
extra native voluntary switches per reply versus Tokio, but fewer than
present. Tracing raised moving CPU to 1.44× / 1.37× native and even
reversed the comparison with present by wake count. Don't turn a short
traced sleep into a native cost. Pinning cuts CPU despite *more* native
switches. With the shared driver a peer can deliver readiness but cannot
run the pinned task: about .20 event-only wakes per reply and a slower tail.

### Instructions, cycles and cache state

Separate `perf stat` windows, all events 100% scheduled. User / kernel
means per reply; CPI is the mean of window ratios. `03` and `17` are
ARM L1D and L2D refills, not direct observations of cache-line transfers.
Only V3 supplied usable `17`; all N2 values were zero. Effective GHz is
counted cycles divided by scheduler CPU ns, **not** a frequency sensor.

| Connections | Arm | Instructions U/K | Cycles U/K | CPI U/K | L1D U/K | V3 L2D U/K | Effective GHz |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | Present | 3,522 / 27,075 | 4,850 / 28,355 | 1.38 / 1.04 | 48.4 / 309.5 | 2.7 / 101.1 | 2.470 |
| 64 | Moving | 3,151 / 25,912 | 6,317 / 29,120 | 2.01 / 1.12 | 55.8 / 327.0 | 19.1 / 119.7 | 2.443 |
| 64 | Tokio | 3,206 / 25,828 | 5,271 / 28,494 | 1.65 / 1.10 | 53.8 / 323.6 | 13.7 / 119.6 | 2.446 |
| 64 | One | 2,643 / 24,112 | 2,858 / 23,533 | 1.08 / .98 | 25.4 / 259.4 | 1.5 / 89.1 | 2.711 |
| 64 | Pin | 2,916 / 25,743 | 4,604 / 25,103 | 1.57 / .97 | 42.7 / 292.4 | 14.0 / 103.8 | 2.403 |
| 1,000 | Present | 3,544 / 32,594 | 5,554 / 33,699 | 1.57 / 1.03 | 49.4 / 321.7 | 21.1 / 197.3 | 2.586 |
| 1,000 | Moving | 3,218 / 31,187 | 6,487 / 33,945 | 2.02 / 1.09 | 56.7 / 338.2 | 26.8 / 200.2 | 2.525 |
| 1,000 | Tokio | 3,270 / 31,339 | 5,568 / 33,643 | 1.70 / 1.07 | 54.1 / 339.7 | 17.8 / 210.7 | 2.524 |
| 1,000 | One | 2,677 / 29,437 | 3,140 / 27,796 | 1.17 / .94 | 26.6 / 268.2 | 8.2 / 181.2 | 2.791 |
| 1,000 | Pin | 2,904 / 30,724 | 4,240 / 28,803 | 1.46 / .94 | 39.3 / 297.5 | 13.7 / 193.9 | 2.528 |

Moving uses **55 / 52 fewer user instructions** than Tokio but **1,046 /
918 more user cycles**; user CPI was higher on every host than either
reference. Versus present, pinning and one worker both support a locality
cost, but switching TIDs also changes which queue, wake and publication
paths execute. At 1,000 even fixed-worker tasks change CPUs frequently.
Neither connection movement nor the extra ~2–3 user refills versus Tokio
identifies the expensive shared line. Effective rates match Tokio within
1% on every host; moving was up to 2.8% below present. One worker has a
higher effective rate as well as less work. No guest exported the sampled
`cpufreq` or `cpuidle` files. Host power states remain unmeasured.

### What to investigate, not adopt

1. **Prefer the previous poller without pinning** (large, high risk).
   The entire pin control saved 2.06–2.19 µs, not a forecast for a hint.
   A helper must still see the task immediately, even if the next callback
   blocks. Reject a hint that reproduces the event-only handoff or tail.
2. **Avoid repeated ownership changes on the ready-to-queue path** (medium,
   high correctness risk). Look for a publication and queue inspection
   that can share an exclusive visit, not another cheaper lock operation.
   The entire helper excess versus Tokio is about 0.5 µs; not all belongs
   to that path. Preserve the post-arm recheck, immediate rings and 3 ms
   rescue. Neither proposal is implemented or priced independently.

### Reproduction and attribution boundaries

Dispatch `prototype.yml`, `groups=[]`, `checks=false`,
`replacement_pilot=tokio-attribution` at `63e88a73`. The
[collector](https://github.com/mkusaka/ritsu/blob/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238/perf/tokio_attribution.py) builds archived `417b11f3`,
not the moving branch tip today, on official stable 1.101.0. It uses the
[fixed client](#launch-cohort) and keeps sockets open 250 ms after the
window. Only the disposable pin build exposes `start_pinned` and routes
connection and short-probe spawns there. Servers share CPUs 0–1, client
2–3. All 500 timing and 400 separate 6 s diagnostic windows passed
(25 million timed and 12 million diagnostic echoes, worst launch p99
68.9 µs, minimum close share .795). Each diagnostic has two passes. The
`samples.jsonl` keys `tool-conns-arm-n` identify the corresponding files.

Use `scripts/prof-assert.py` at `30b2aa37` (`perf_samples` with `cycles`,
`quality` and `shares` on `profile-*.txt.gz`); period 40,009, no stacks.
Use `perf/costgate.py::print_growth` on the resulting per-symbol ns maps.
Its fixed-clock ARM `echo-script` instruction map is for present only;
it shares symbols such as the atomic helpers, not counts or call sites.
`ir.json` is a separate `scripts/ir-debug.py` release build. For the
allocation above, match physical leaves once, in this order within mode:

- User: `__aarch64_` prefix; then names containing `ritsu_core_proto::`,
  `ritsu::`, `tokio::`, `mio::`, `server::`, `epoll`, `futex`, `syscall`,
  `sendto`, `recvfrom`, `_send`, `_recv`, `clock_gettime`, `gettimeofday`
  or exactly `send`, `recv`, `read`, `write`.
- Kernel network: `(^|_)(tcp|ip_|ip6|ipv[46]|net|sk|sock|inet|dev_|nf|dst|route|napi|udp|loopback|gro_|xfrm|neigh|gso|qdisc|sendto|recvfrom|sendmsg|recvmsg|csum|checksum)`.
  Then wait/scheduler: `epoll|(^|_)epi?_|eventfd|pollwake|poll_wait|futex|sched|_task_|task_tick|wake_up|wake_q|wakeup|ttwu|pick_next|switch_to|try_to_wake|runqueue|check_preempt|update_curr|update_load|update_rq|update_cfs|hrtimer|timerqueue|do_nanosleep`.
- Everything else remains in the denominator and residual. These groups
  describe where samples landed, not which higher-level operation caused them.

## Round four: attribution plan

Return to the **unmodified shared moving base** at `417b11f3` (same runtime
as `37ec8bcf`), not the rejected queue or the five removals. Use its present
and Tokio 1.55.0 controls too. On five free GitHub ARM64 hosts compare
64 and 1,000 established connections, five 64-byte echoes each ms. Rotate
all five arms for ten 10 s rounds per host, 500 ms warm-up. Same two CPU
set even for one moving worker. The other control sends the same Send
future to `start_pinned` on the accepting worker, not a separate local
future wrapper. Use that route also for the short child in `probe help`
(200 blocks, two workers, separate from echo). Predict that the pinned
child cannot meet the 3 ms goal behind the 50 ms block. No adoption vote.

Require 50,000 launches, replies and samples, launch p99 ≤100 µs, ≥75%
close sends, disjoint cores and ≥8 common rounds. Pair before aggregating.
Use host medians of paired ratios for effects. For an additive budget use
**means of paired differences**, equal host weights. In separate repeated
windows require the same arrival checks and exact counts for the duration.
Use untraced scheduler CPU and cgroup user/system splits; cross-check with
privilege-separated PMU counts and a cycle profile. Price mutually exclusive
self samples only, retaining unknowns. Require ≥1,000 samples, ≤5% unknown
weight and count, no loss, and compare repeats. Claim 80% only if named,
non-overlapping costs net that much of each positive gap on both passes;
otherwise report what is missing. No sum of overlapping interventions.

- Predict more short sleeps and unproductive wakes if the kernel dominates.
  Join switch-out, actual wake and next run, not futex *attempts*. Count
  service through the next sleep, across preemption; distinguish positive
  socket transfers from event delivery alone. Off-CPU wait isn't CPU cost.
- If connection movement dominates, pinning should recover most (>50%) of
  the gap and reduce changes of CPU per socket and data refills. Compare a
  single worker; neither control fixes a worker to one CPU. Check both depths.
- More instructions should track user cycles at comparable CPI. Check
  effective cycles per CPU second and guest idle/frequency visibility before
  blaming clock states. Compare caller activity to the worker acceptance
  path, not to the [fresh listener](https://github.com/mkusaka/ritsu/blob/ed738ead129132f85c1cd8289b7da9d6b6321ddec4a351fc1c1070a2afe4fad2/docs/fresh-lifecycle.md#which-thread-accepts).

## Serialized retry pilot

[Run 53301577387](https://github.com/mkusaka/ritsu/actions/runs/53301577387)
measured `81d7255a` against `46a7227d` (Before), present Ritsu and Tokio
1.55.0 on GitHub-hosted Linux, official stable 1.101.0. This predates the
separate HTTP test-clock backport. `prototype.yml`: `groups=[]`,
`checks=false`, `replacement_pilot=tokio-sum`. Ten rotated rounds per host,
two server CPUs separate from the client, shared layout, portable builds.
All 1,352 records were valid, including 960 paced windows with 50,000
launches, replies and samples each (worst launch p99 91.9 µs). Use
[host medians then median of ratios](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/docs/task-core-swap-checks.md#rule-of-the-free-runners).
The repeat uses fresh processes of After and present against the same Tokio
samples. The independent [operation counts](#round-three-counts) are not
from these binaries or hosts.

| Burst CPU | Hosts | Before / Tokio | Before / present | After / Tokio | After / present | Repeat / Tokio | Repeat / present | After / Before |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **ARM64** | 5 | 1.0534 | 1.1325 | **1.0502** | **1.1153** | 1.0466 | 1.1113 | 0.9849 |
| Neoverse N2 | 4 | 1.0459 | 1.1180 | 1.0569 | 1.1149 | 1.0600 | 1.1003 | 0.9973 |
| Neoverse V3 | 1 | 1.0736 | 1.1977 | 1.0223 | 1.1405 | 1.0220 | 1.1358 | 0.9522 |
| **x86-64** | 3 | 1.0262 | 0.9408 | **1.0327** | **0.9413** | 1.0386 | 0.9437 | 1.0052 |
| Xeon 6975P-C | 2 | 1.0325 | 0.9150 | 1.0361 | 0.9181 | 1.0437 | 0.9410 | 1.0035 |
| EPYC 9V45 | 1 | 0.9923 | 0.9845 | 0.9974 | 0.9896 | 0.9935 | 0.9824 | 1.0052 |

The ARM64 saving versus Before was 1.51% at the median but ranged from a
5.34% loss to a 10.44% saving. The biggest saving was on N2 host 1,
where restarting After alone cost 6.76% more. Do not infer a uniform gain
or a price per RMW. First starts missed Tokio on three ARM hosts and
present on four. Repeats missed on four and five. This is a pilot, not a
stage vote.

**Other workloads.** All ratios below use first starts except for the
single-tail vote. The extra controls are not grounds for excluding CPU.

- Single CPU versus Before / Tokio / present: ARM64 0.996 / 1.021 / 0.950,
  x64 0.992 / 1.029 / 0.969. Burst p99 versus Before: ARM64 0.998,
  x64 1.000. EPYC burst p99 was 28.75 µs Before, 32.35 After and 28.65
  on repeat. No reproducible EPYC increase from those two starts.
- `replacement_judge.single_votes` kept four ARM64 votes (0.962–0.977×
  present); host 1's present pair disagreed. Only x64 host 3 voted. That
  Xeon's single p99 was **151.55 / 162.30 µs** After vs **28.20 / 28.45**
  present: 5.540× by the duplicate rule. Before was already 154.65 and
  Tokio 129.70. On the other Xeon both pairs disagreed (92.90 / 158.20 vs
  34.30 / 30.85); the EPYC present pair disagreed too. A serious host
  warning, not evidence that this change caused it. Neither architecture
  supplied nine votes. Do not combine these with the [earlier pilot](#unrestricted-retry-pilot).
- HTTP/1.1, serial 64-byte up/down, 320 × 4,000 requests, zero errors.
  CPU / p99 / rate relative to Before: ARM64 0.963 / 0.982 / 1.010,
  x64 0.999 / 1.000 / 1.001. Relative to present: 0.933 / 1.011 / 0.990
  and 0.933 / 1.005 / 1.002. One ARM host reached 1.034× Before CPU;
  worst p99 and rate versus present were 1.098 and 0.957. Host outliers
  are not a veto, but these pilots cannot certify non-regression.
- Held p99, worst two / one / half CPU in ms: ARM64 1.9994 / 1.9953 /
  1.9984; x64 1.9933 / 1.9884 / 1.6162. No loss in 4,800 After blocks.
  Half quotas throttled; every disabled-help After control reached at least
  46.03 ms median. This tests help behind callbacks, not a scheduling bound
  for a preempted queue visitor.

**Next question:** can we reduce the number of exclusive visits rather
than substitute fences for RMWs, without delaying visible work across a
callback? The results do not isolate the fence, the idle edit or the
borrowed waker. Do not adopt the unsafe paths on these results.

## Round three: breaking schedules and screen

Control `46a7227d` retains all five independent edits, including the empty
hint only for speculative pops. The following are predictions, not results.

1. **Queue.** Leave a single runnable A. The owner reads the front, a
   thief reads the same front, then both run A. Two Release announcements
   and Acquire observations alone still allow both to see the initial
   clear flags. A second thief can also overlap the first if either can
   clear the other's reservation. Never borrow the owner path by worker
   number: worker zero of a foreign runtime can run concurrently. A private
   newest slot or deferred delivery hides A when the next user waker blocks.
2. **Idle.** A publisher sees an awake worker; the worker arms and reads
   a stale empty hint, then parks forever. Keep the synchronized second
   inspection. A role holder can return on timeout without a token, and a
   delayed ring can reach a later wait: neither the queue nor a successful
   park says that somebody claimed this sleep. A worker with no watch cannot
   have a resting watcher to relieve. A cleared bit need not be cleared again
   if only this worker can rearm it.
3. **Poll.** A future clones the waker and returns Pending. Cancellation
   drops the runnable and roll reference; the clone is called from a foreign
   thread. A bitwise borrowed clone is dangling. Dropping the temporary as
   an owner instead can free the task during unwinding. Keep the poll Arc
   alive through the borrow and charge each escaping clone exactly once.
4. **Target.** A worker selects an LSE loop but the enqueue occurs in a
   generic non-inlined callee or on a foreign thread. Enabling LSE globally
   in a portable binary instead can fault on that foreign thread on an older
   machine, even before worker selection.
5. **Client.** A warm send finishes just after the left boundary and the
   last timed send finishes before the right. A finish-time count can then
   exceed the launch cohort by one. Count the same cohort through drain;
   a missing or misrouted reply must still fail.

### Which end is contested?

Successful uncontended path, excluding resize, allocation and reclamation.
A reservation is exclusive, not a promise of lock-free progress.

| Algorithm | Owner push / pop RMWs | Steal | Mismatch or choice |
| --- | --- | --- | --- |
| [Tokio 1.55.0](https://docs.rs/crate/tokio/1.55.0/source/src/runtime/scheduler/multi_thread/queue.rs) | 0 / 1 head CAS | 2 successful head CASes, reserve then finish | FIFO, visible half; its separate private slot is not available to a helper. |
| [Dynamic circular deque](https://doi.org/10.1145/1073970.1073974) | 0 / 0 except last-item CAS; pop fence | 1 CAS for one oldest item | Newest-first owner, not FIFO; changing to batch theft changes the last-item race. |
| [crossbeam-deque 0.8.8](https://docs.rs/crate/crossbeam-deque/0.8.8/source/src/deque.rs) | 0 / 1 fetch-add FIFO (undo on loss); LIFO like the circular deque | FIFO batch 1 front CAS, LIFO repeated claims | FIFO owner still pays; copying descriptors speculatively needs storage and reclamation rules. |
| Local announcement plus peer reservation | 0 / 0, one SC fence per visit | 1 successful CAS per victim batch, Release clear | Keep the verified deque operations, not speculative copies of intrusive task rights. A contended owner yields its announcement and competes as a peer. |

Use the last design: all arrivals, the optional stealable newest slot,
three-turn streak, pinned alternation, ceiling half capped by haul, roll and
close share the same exclusive interval. No callback inside it. Test for
stalling behind a preempted visitor; this is still mutual exclusion.
Predict at least 5 fewer RMW attempts per burst reply including two poll
references, not proportional CPU savings. Compare separate counted builds
and uninstrumented GitHub-hosted paired runs, ten rotated rounds, present
and trial duplicate starts, five ARM and three x64 hosts, as in the
[previous pilot](#portable-pilot-results). Require burst CPU ≤1.03× both
Tokio and present, no other regressions including singles and HTTP, no lost
help and held p99 ≤3 ms. Keep the [duplicate vote](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/docs/task-core-swap-checks.md#rule-of-the-free-runners)
and validity rules; missing votes are inconclusive. No freeze or changed
limits. Keep timer gates, accept placement and lookout policy out of scope.

### Idle cuts

Of 5.970 Idle RMWs at the end of round two, 2.014 were own-queue checks,
0.028 peer checks, 2.628 lookout attendance, 0.657 arming and 0.643 park
attempts. The local announcement replaces the first pair, not the need to
inspect after arming. The 1.066 SC loads here check stopping and actual
park state, neither implied by a queue. Keep both. The two gate visits
protect attendance **before** arm and **after** leave, including a wait
that never starts; an event wait covers neither interval. A notification
can arrive without a queue insertion; a timed return can race a coalesced
set. Keep the park CAS and acquiring take. On exit check the worker's bit
instead of looking for a resting watcher in the unwatched configuration;
only a still-set bit needs a clear. The watched path must do both checks.
See the [SC proof boundary](core-park-proof.md#queue-ownership) and
`watch.rs` (`WriteResting`, `bits_cleared`, `clear_asleep`).

### Poll reference

Keep `Wake` and the standard library's raw-waker vtable. Like the scoped
borrow in [futures-task 0.3.34](https://docs.rs/crate/futures-task/0.3.34/source/src/waker_ref.rs),
no new strong count is needed for a temporary. Instead of maintaining four
custom vtable functions, [lend a pointer copy](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/crates/ritsu-core-proto/src/task/poll_waker.rs)
to the allocation- and atomic-free `From<Arc<_>>` conversion. `ManuallyDrop`
suppresses the matching release even on panic. Only a shared `&Waker`
reaches the poll; the original Arc cannot be moved until that borrow ends.
Clones are ordinary owned wakers, including across cancellation or thread
migration. A successful by-reference wake still clones for the queue.

The [count model](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/crates/ritsu-core-proto/proofs/poll_waker.rs) conserves
`strong = other + owning clones + poll owner` by induction. The two wrong
controls omit the clone credit or release on a borrowed wake. This trusts
Arc, the standard conversion, no unwinding during that conversion and Rust
lifetimes; it does not verify the pointer copy. Miri exercises a panic and
last-owner transfer; Loom races the real task against abort and a late wake
but doesn't model std Arc internals.

### Direct LSE

The [compiler investigation at ef685534](https://github.com/mkusaka/ritsu/blob/ef685534f98f21c597a3569ea7cfb0ef3d7832d7a024ab551631799e4a8691b4/docs/rust-version.md)
found the same helper families: more instructions per atomic on Rust
1.101, not more operations. Spawn/join is not an echo price. A worker-only
`target_feature` does not specialize the driver, task vtables, foreign wakes
and precompiled std. Do not call a private initializer or require a new
CPU in the portable library. For an **application deployed only on LSE
hosts**, build a separate executable, for example:

```sh
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS='-Ctarget-feature=+lse' \
  cargo +stable build --release --locked --target aarch64-unknown-linux-gnu
```

Select it **before process startup**, e.g. from deployment inventory
requiring Linux HWCAP_ATOMICS on every eligible CPU. Ship the unflagged
build to older or unknown hosts. The flag covers rebuilt application and
dependency code, not all of prebuilt std. Check direct `cas`, `swp` and
`ldadd` at the hot call sites in optimized disassembly. Only the earlier
[equal-build control](#equal-arm64-targeting) rebuilt std too. Use ordinary
portable targets on both sides of round three.

### Launch cohort

For paced traffic count completions and latency samples by actual launch,
not completion or scheduled due time. Include drain replies but exclude
warm launches even if they finish inside the window. When a prior reply
blocked a send, measure latency from its original due time as before.
`paced_replies_follow_launch_through_drain` covers both boundaries and
the middle; closed-loop throughput remains completion-based. Require exact
agreement of launches, sequence-checked replies and samples. Do not restore
the old discarded round. Use `tokio-sum` and `tokio-lines` at the new head
against `46a7227d`, with the fixed client in both builds. Count successful
local/peer visits separately from Linux locks and driver claims; count SC
reservation fences separately from loads and RMW attempts.

### Guard and progress checks

Discard both the [counts](https://github.com/mkusaka/ritsu/actions/runs/53287647911)
and [timings](https://github.com/mkusaka/ritsu/actions/runs/53287651432) at
`88d2ef51`. Both Miri borrow models rejected the [queue handoff](core-park-proof.md#queue-ownership):
a reference in a by-value drop argument stayed protected past release.
The immediate-reentry test reproduced both failures on the old guard.
`69101aef` borrows only on dereference. On that revision:

- [Verus](https://github.com/mkusaka/ritsu/actions/runs/53290188306/job/165032934576)
  verified the deque (29), duty (207) and poll counts (2). It rejected a
  non-owning clone and a decrement on a borrowed wake. The weak cut (14,
  including its imported queue lemmas) now explicitly instantiates the
  predecessor exit. Removing an SC order implication failed the postcondition.
- [GenMC](https://github.com/mkusaka/ritsu/actions/runs/53290188306/job/165032934634)
  completed seven executions each under RC11 and IMM. Removing the actual
  owner fence allowed duplicate front access under **both** models.
- [Miri](https://github.com/mkusaka/ritsu/actions/runs/53290188306/job/165032934606)
  passed immediate reentry and unwinding with an escaping clone under both
  borrow models. Neither this nor the count proof establishes general pointer
  validity. Review both unsafe adapters and [the remaining proof boundaries](proof-gap-review.md)
  before considering adoption.

The two-thread cut missed a [three-way retry problem](core-park-proof.md#queue-ownership).
The full shutdown/spawn Loom test exhausted the branch bound. Keep the
`69101aef` measurements as evidence about the **rejected** unrestricted
retry loop, not the final retry policy. `81d7255a` first tries the same
one-CAS path. On conflict it releases any claim before entering a mutex
that permits just one waiter to retry. Neither an uncontended peer nor a
successful owner announcement takes that mutex. This adds no fairness
or scheduling guarantee. The [same shutdown race](https://github.com/mkusaka/ritsu/actions/runs/53301567655/job/165068658041)
passed in 23.2 s on stable and 22.3 s on Ohm. Both ran all four runtime
Loom tests; stable later failed a separate HTTP compatibility fixture.
[Miri](https://github.com/mkusaka/ritsu/actions/runs/53301567655/job/165068658053)
passed the new withdrawal test under both borrow models. The old path
failed it: a retry still held the flag. [Verus](https://github.com/mkusaka/ritsu/actions/runs/53301567655/job/165068658119)
and [GenMC](https://github.com/mkusaka/ritsu/actions/runs/53301567655/job/165068658016)
repeated the same positive and negative checks.

### Round three counts

**9.650 fewer RMW attempts per reply**, beating the prediction of five on
all five hosts (9.48–9.92). After is below Tokio on this count alone.
It still executes **3.976 queue SC fences** and **27.444 SC loads** per
reply. A fence is neither a load nor an RMW. No CPU price follows from
this diagnostic build.

[Run 53301571884](https://github.com/mkusaka/ritsu/actions/runs/53301571884),
`tokio-lines` at `81d7255a`, Rust 1.101.0, five N2s. Two jobs failed:
launch p99 reached 205.3 µs on host 1 round 0 (After) and 157.2 µs on
host 5 round 1 (Before). Exclude both entire triplets. The eight
remaining triplets give 400,000 replies per arm. [Source ledger](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/tokio-sites-53301571884.csv):
344 rows, `stock` = Before `46a7227d`, `after` = `81d7255a`. Reconciled
PC and operation counts to the sample totals and every host column.
As below, **RMW attempts / mutex and driver wins / SC loads**. The new
queue visits are **not** mutex or driver wins.

| Reply step | Tokio 1.55.0 | Before | After |
| --- | ---: | ---: | ---: |
| Idle | 4.042 / 1.280 / 0.000 | 6.140 / 2.400 / 1.089 | 4.042 / 1.351 / 1.085 |
| First packet | 3.318 / 1.348 / 0.449 | 3.087 / 1.770 / 7.346 | 3.126 / 1.790 / 7.384 |
| Resolve edge | 3.000 / 1.000 / 0.000 | 3.834 / 1.417 / 1.000 | 3.844 / 1.422 / 1.000 |
| Notify task | 1.000 / 0.000 / 0.000 | 3.000 / 1.000 / 0.000 | 1.000 / 0.000 / 0.000 |
| Search and recruit | 4.032 / 0.429 / 0.814 | 1.537 / 0.000 / 7.803 | 1.508 / 0.000 / 7.721 |
| Unpark | 2.986 / 0.846 / 0.000 | 2.385 / 0.636 / 0.227 | 2.382 / 0.635 / 0.228 |
| Steal and poll | 2.690 / 0.860 / 0.000 | 3.897 / 1.949 / 0.000 | 0.000 / 0.000 / 0.000 |
| Task storage | 2.000 / 0.000 / 0.000 | 2.000 / 0.000 / 0.000 | 1.000 / 0.000 / 0.000 |
| Run | 2.000 / 0.000 / 0.000 | 4.000 / 0.000 / 1.000 | 3.000 / 0.000 / 1.000 |
| Socket loop | 3.000 / 1.000 / 0.000 | 3.000 / 1.000 / 6.000 | 3.000 / 1.000 / 6.000 |
| Back to sleep | 0.000 / 0.000 / 0.000 | 0.679 / 0.000 / 1.028 | 0.434 / 0.001 / 1.025 |
| Shared readiness change | 0.000 / 0.000 / 0.000 | 3.000 / 0.000 / 2.000 | 3.000 / 0.000 / 2.000 |
| Mutex slow path | 0.036 / 0.000 / 0.000 | 0.058 / 0.000 / 0.000 | 0.019 / 0.000 / 0.000 |
| Queue caller unavailable | 0.000 / 0.000 / 0.000 | 0.000 / 0.000 / 0.000 | 0.612 / 0.016 / 0.000 |
| **Total** | **28.103 / 6.763 / 1.263** | **36.617 / 10.171 / 27.492** | **26.967 / 6.215 / 27.444** |

RMW totals: 11,241,223 / 14,646,880 / 10,786,981. The zeros for After
in Steal and poll do **not** mean steals are free. The common queue
adapter has no inlined scheduler caller. Charge its operations once, not
to each of Idle, Notify and Steal. Of 1,360,711 owner announcements,
1,355,583 succeeded and 5,128 fell back to the peer path. Of 232,334
peer CAS attempts, 229,597 reserved the flag, 4,201 of those withdrew on
seeing an owner, and 225,396 completed visits. The retry gate accounted
for 6,279 mutex acquisitions. The 3.952 queue visits plus 6.215 mutex
and driver wins are still 10.167 exclusive entries per reply, versus
10.171 Before. What changed was **how** the worker got exclusivity.
Task storage plus Run lost exactly two Arc operations. Sleep-exit ANDs
fell from 271,343 to 173,211 while Idle still has two lookout gate visits
per sleep attempt.

### Unrestricted retry pilot

[Earlier counts](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/tokio-sites-53290193562.csv) from [run 53290193562](https://github.com/mkusaka/ritsu/actions/runs/53290193562)
at `69101aef`: four N2s and a V3. Exclude host 1 round 1 and host 4 round 0
(Tokio launch p99 121.1 and 316.4 µs; two failed jobs). The eight complete
triplets gave 27.956 / 36.506 / 26.757 RMW attempts for Tokio / Before /
After and 3.970 queue fences After. The two visit IDs under `local` share
a PC without a line; the unique probe at that revision was `access.rs:165`.
Do not pool either pilot or price the retry gate across unrelated hosts.

[Run 53290199889](https://github.com/mkusaka/ritsu/actions/runs/53290199889)
at `69101aef`: 80 paired rounds each for bursts, singles and HTTP. All
960 paced windows agreed on 50,000 sends, samples and replies. Burst CPU
ratios to **Tokio / present** on ARM64 were 1.024 / 1.119 (repeat 1.022 /
1.117); all five hosts missed present on both starts. Two N2s gave 1.056 /
1.093, three V3s 1.024 / 1.121. Against Before, N2 was 1.008 and V3
0.966. The mix matters. The three x64 hosts gave 1.011 / 1.005 overall.

Single CPU was 1.002 / 1.006 of Before on ARM64 / x64. The [vote](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/docs/task-core-swap-checks.md#single-arrival-p99-votes-for-attempt-2)
accepted all five ARM64 pairs and both EPYCs, not the Xeon 6975P-C:
132.2 and 145.95 µs After differ by 1.104×, above 1.10. Before already
had 131.45 µs, versus 31.95 / 32.25 present and 37.5 Tokio. This is a
repeat warning, not a single-tail verdict. Neither architecture has nine
votes. HTTP CPU and p99 stayed below 1.03× Before and rate above 0.98× on
every host. Worst held p99 was 2.003 ms with zero losses in 4,800 blocks;
half quotas throttled and disabled help reached at least 47.41 ms median.
These are pilot observations, not evidence to overlook the Loom failure.

## Operations by reply step

**The 50–80 lead was wrong.** Before the edits, the candidate made 13.37
more RMW attempts than Tokio. The largest differences were scheduling a wake,
popping and stealing, and entering sleep. Tokio did **more** RMWs when
searching and recruiting. Even a similar number of successful steals does
not imply a similar number of queue locks.

[Exact integers by source line, operation and host](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/tokio-sites-53270741288.csv)
from [run 53270741288](https://github.com/mkusaka/ritsu/actions/runs/53270741288)
at `a74f9ceb`. Each cell is **RMW attempts / successful locks / SC loads**
per reply. Locks include Linux mutex acquisitions and exclusive driver
claims; their atomic attempts are already in the first column of each triple.
Failed and weak CAS attempts count, plain stores do not. For this inventory
sum integers across complete triplets, divide by 250,000 replies per arm,
round only for display. This is not the host-median timing judgment.

| [Step](#follow-one-reply) | Tokio 1.55.0 | Shared `f3638d87` | After `dee4cf9d` |
| --- | ---: | ---: | ---: |
| Idle | 3.924 / 1.241 / 0 | 6.028 / 2.359 / 1.072 | 5.970 / 2.335 / 1.066 |
| First packet | 3.219 / 1.308 / 0.436 | 2.969 / 1.702 / 7.165 | 2.974 / 1.704 / 7.156 |
| Resolve edge | 3 / 1 / 0 | 3.807 / 1.404 / 1 | 3.816 / 1.408 / 1 |
| Notify task | 1 / 0 / 0 | 5 / 1 / 0 | 3 / 1 / 0 |
| Search and recruit | 3.947 / 0.414 / 0.794 | 1.565 / 0 / 7.888 | 1.526 / 0 / 7.821 |
| Unpark | 2.902 / 0.824 / 0 | 2.358 / 0.633 / 0.223 | 2.350 / 0.634 / 0.219 |
| Steal and poll | 2.657 / 0.839 / 0 | 6.143 / 3.071 / 0 | 3.977 / 1.988 / 0 |
| Task storage | 2 / 0 / 0 | 2 / 0 / 0 | 2 / 0 / 0 |
| Run | 2 / 0 / 0 | 4 / 0 / 1 | 4 / 0 / 1 |
| Socket loop | 3 / 1 / 0 | 3 / 1 / 6 | 3 / 1 / 6 |
| Back to sleep | 0 / 0 / 0 | 1.101 / <0.001 / 1.016 | 0.658 / <0.001 / 1.008 |
| Lifetime and written lines | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 |
| Shared readiness change | 0 / 0 / 0 | 3 / 0 / 3 | 3 / 0 / 2 |
| Mutex slow path | 0.024 / 0 / 0 | 0.070 / 0 / 0 | 0.065 / 0 / 0 |
| **Total per reply** | **27.673 / 6.627 / 1.230** | **41.040 / 11.170 / 28.363** | **36.335 / 10.070 / 27.271** |
| **Integer check** | 6,918,218 / 1,656,789 / 307,449 | 10,260,083 / 2,792,537 / 7,090,771 | 9,083,628 / 2,517,457 / 6,817,704 |

- **Locks.** Mutex wins alone: 6.191 / 10.734 / 9.635. The driver added
  109,051 / 109,149 / 108,756 wins on 162,094 / 109,250 / 108,858 attempts
  (`util/try_lock.rs:49,55` vs `marks.rs:306`). Counting all attempts as
  acquisitions would particularly distort Tokio. The futex mutex CAS and
  swap sites contributed 12.406 / 21.538 / 19.334 RMWs, including the
  shared bell guard releases inlined to `driver.rs:392` (0.204 / 0.205).
  That's **9.13 of the original 13.37 extra attempts (68%)**, not 68% of
  CPU. Only 0.046 extra attempts came from `Mutex::lock_contended`.
- **What disappeared.** The local home clone at `runtime.rs:530,532` cost
  exactly two RMWs. The pop at `runtime.rs:1275` took 2.075 locks/reply,
  falling to 1.008 at `:1282`; the locked `has_work` check stayed at
  1.015→1.007. The extra clear at `marks.rs:161` went from 0.436 to zero.
  `readiness.rs:283` lost one SC load on the shared change path; the
  eliminated `OnceLock` lookup was not an SC load. In all **4.706 fewer
  RMWs** (35.2% of the excess); other rates can change with the schedule.
- **Attribution.** Count each PC once using its inline chain, not once per
  frame. Idle includes the sleep gate and `has_work` (also used by patrol);
  First packet includes role checks, event gates and timer reads. Charge
  offer masks to Search and recruit, condition-variable calls to Unpark,
  injection checks to Steal and poll, stored waker references to Task storage
  and poll references to Run. The lifetime row has no separate steady-state
  site. Tokio's return to sleep is already in Idle. Keep the non-inlined
  readiness `change` used by both edge and clear, and the mutex retry path,
  separate rather than guessing callers. These are source buckets, not a
  temporal trace or measurements of line transfers.

**Coverage and reproduction.** Dispatch `prototype.yml` with `groups=[]`,
`checks=false` and `replacement_pilot=tokio-lines` at the linked revision.
All five jobs finished counting, but four failed validation: six launch
p99s were 150–323 µs against 100. Keep only host:round 2:0, 3:0, 3:1,
4:1, 5:0 (zero-based rounds; 2 and 4 V3, 3 and 5 N2). Host 1 had no
complete triplet. For every included `sites-{arm}-{n}.sites` sum each
`0xPC operation count` by operation and check against `samples.jsonl`.
The CSV keeps source frames inside out, omitting generic wrappers and the
Tokio `runtime/scheduler/multi_thread/` prefix. `load` means SC; `lock`,
`try_lock` and `driver_claim` are successes; every other key is an RMW.
Use the [instrumented std](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/atomic_sites.py) for futex line numbers.
The counter self-test must also match before collecting any window.

The [earlier line run](https://github.com/mkusaka/ritsu/actions/runs/53263940044)
at `1916a8d8` counted only mutex successes, not exclusive driver wins. It
independently found host medians of **28.13 / 41.07 / 36.43 RMWs** and
1.27 / 28.39 / 27.37 SC loads. All five N2s contributed, eight complete
triplets (400,000 replies per arm); host 4 round 0 and host 5 round 1
failed launch p99 (119 and 179 µs). No pooling across runs. These counts
are exact for the [probed Rust operations](#counting-the-operations-before-the-second-run),
not claims about native timing or every instruction executed inside libc.

## Equal ARM64 targeting

**Both engines benefit in instructions; the CPU gap survives.** On five
Neoverse-N2 jobs the median paired cost ratio was 1.0750 portable, 1.0470
with std rebuilt generic and **1.0597** with std and all target crates
built `+lse`. Every LSE pair missed 1.03. The paired change from rebuilt
standard library to rebuilt with LSE was +1.28 percentage points (−6.15 to
+4.50); the prediction of a reliably smaller gap failed. Do not attribute
the difference between portable and rebuilt to LSE. Outlined helper calls
in disassembly dropped from 2,653/4,046 to zero for Tokio/shared.

[First dispatch](https://github.com/mkusaka/ritsu/actions/runs/53254013309),
`306bb729` building `f3638d87`: all 300 timing and 80 PMU records passed
before **each job failed** processing its first profile. The omitted IP
field suppressed symbols. Keep only those completed tools from that run.
CPU µs/reply, averaged duplicate medians; subtract and divide within host.

| Host | Portable Tokio / shared | Rebuilt Tokio / shared | Rebuilt LSE Tokio / shared | LSE ratio |
| --- | ---: | ---: | ---: | ---: |
| 1 | 10.326 / 11.156 | 10.314 / 10.734 | 10.321 / 10.879 | 1.0540 |
| 2 | 10.493 / 11.346 | 10.153 / 11.423 | 10.434 / 11.097 | 1.0635 |
| 3 | 12.287 / 12.889 | 12.205 / 12.688 | 12.044 / 13.063 | 1.0846 |
| 4 | 12.151 / 13.000 | 12.199 / 12.877 | 12.112 / 12.786 | 1.0557 |
| 5 | 11.777 / 12.661 | 11.658 / 12.205 | 11.555 / 12.245 | 1.0597 |
| Median duplicate spread | 0.435 / 0.121 | 0.266 / 0.208 | 0.498 / 0.386 | |

On separate counters, enabling LSE on the rebuilt pair saved 294 user
instructions (248–346) and 163 user cycles on shared, **187** (123–235)
and **110** on Tokio. The LSE pair still cost 655 more user cycles
(563–898) despite 139 fewer user instructions. Kernel delta +343 cycles
(−758 to +1,609). These do not isolate individual atomics.

## Where user cycles land

[Second dispatch](https://github.com/mkusaka/ritsu/actions/runs/53256567814),
`aa3abd89` building the **same merge**. Four N2 and one V3, all 40 PMU
and 40 profile records valid. These jobs then failed linking the separate
counter: the C compiler emitted calls to helpers the inline-only Rust
build did not supply. Target the C object for LSE too and reject such
references with `nm`. No timings or operation counts from that failure.

For each host and arm pool two `perf record -e cycles:u -c 40009` runs.
Multiply each leaf's share by the mean split `perf stat` user cycles/reply
on that host, then take paired medians. 70,756/87,336/89,338/84,885 samples
respectively. Includes setup and close, not just replies. Full leaf names,
counts and sampled IPs are in `profile-*.json` and `profile-*.leaves`.
Tokio has no rescue clock to disable. Clock is the override build with
its native setting; Off changes only that setting.

| Sampled function or family, user cycles/reply | Tokio | Shared | Clock | Off | Shared − Tokio | Off − Tokio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `__aarch64_cas4_acq` | 653 | 1,137 | 1,194 | 1,182 | +465 | +536 |
| `__aarch64_swp4_rel` | 380 | 822 | 862 | 824 | +444 | +419 |
| `__aarch64_cas4_acq_rel` | 0 | 431 | 432 | 455 | +431 | +455 |
| `__aarch64_cas8_acq_rel` | 631 | 15 | 11 | 14 | −616 | −618 |
| `__aarch64_ldset8*` and `ldclr8*` | 92 | 486 | 486 | 460 | +386 | +393 |
| `__aarch64_ldadd8*` | 428 | 409 | 410 | 392 | −23 | −36 |
| **All `__aarch64_*` including the above** | 2,336 | 3,803 | 3,966 | 3,875 | **+1,495** | **+1,622** |
| `Mutex::lock_contended` | 14 | 38 | 45 | 41 | +24 | +27 |
| `run_worker` vs `Context::run*` | 298 | 292 | 359 | 360 | −35 | −63 |
| `Shared::patrol` | 0 | 67 | 61 | 0 | +67 | 0 |
| `readiness::*` vs `scheduled_io::*` | 97 | 116 | 132 | 123 | −1 | 0 |
| `driver::*` | 102 | 145 | 116 | 124 | +6 | +7 |
| `split::poll_*` vs `net::tcp::*` | 208 | 272 | 253 | 239 | +66 | +28 |
| **All resolved non-helpers** | 1,559 | 1,658 | 1,518 | 1,300 | −244 | −406 |
| **Unknown including vDSO** | 1,196 | 1,041 | 1,027 | 1,035 | −189 | −200 |
| **Total** | 5,207 | 6,463 | 6,366 | 6,186 | **+1,111** | **+981** |

The two mutex-shaped helpers together account for **+938** (856–956)
sampled cycles on stock and **+992** with regular looks off. Not slow-path
locking alone. The 32-bit readiness and 64-bit task/queue differences have
opposite signs. A helper includes its atomic, not just dispatch. A leaf
can also catch a stall from a previous instruction (PMU skid); a shared
symbol does not identify a caller. Neither adding medians nor pricing each
call at that sampled average gives a causal saving. The equal-targeting
result rules out recovering the whole sampled difference by inlining.

[Repeat 53260464894](https://github.com/mkusaka/ritsu/actions/runs/53260464894)
at `dee4cf9d`, still measuring `f3638d87`, completed on three N2s and two
V3s. All 100 records valid. Stock and Off had +974 and +1,009 user cycles;
the mutex-shaped pair again stood out (+847 and +749). The 20 counted
windows passed the planted check. Across 500,000 replies per engine,
median host RMW counts were **41.04 vs 28.07**, mutex acquisitions 10.73
vs 6.32, SC loads 28.42 vs 1.26. No host approached 50 RMWs. This build
retained symbols but Cargo stripped source lines. Use it for totals only;
the line run explicitly keeps release DWARF and checks its presence.

## Portable pilot results

[Eight-host pilot](https://github.com/mkusaka/ritsu/actions/runs/53260469556)
on `dee4cf9d` (After) versus `f3638d87` (Before), present Ritsu and Tokio
1.55.0. This is the measured revision, not the later merge of main's HTTP
cancellation changes. The [five edits](#portable-changes-under-test) together saved a
median **1.13% of Before** on ARM64 (−2.01% to +2.72%). The per-host share
`(After − Tokio) / (Before − Tokio)` left **77.9%** of the gap (60.9–173.5%).
This is the unremoved share in this pilot, not an estimate of the price of
one RMW. The second After start missed on four of five hosts too. Do not
combine this saving with the original clock or one-sided build effects.

| Burst CPU, µs/reply | Before | After | Restart | Present | Tokio | Before/Tokio | After/Tokio | Restart/Tokio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| ARM 1 N2 | 11.067 | 10.766 | 11.102 | 10.329 | 10.297 | 1.075 | 1.046 | 1.078 |
| ARM 2 V3 | 6.955 | 6.862 | 6.844 | 5.972 | 6.574 | 1.058 | 1.044 | 1.041 |
| ARM 3 V3 | 7.105 | 7.044 | 7.032 | 6.101 | 6.748 | 1.053 | 1.044 | 1.042 |
| ARM 4 N2 | 11.699 | 11.934 | 11.714 | 11.086 | 11.380 | 1.028 | 1.049 | 1.029 |
| ARM 5 N2 | 11.929 | 11.794 | 11.807 | 10.816 | 11.319 | 1.054 | 1.042 | 1.043 |
| x64 1 EPYC 9V45 | 11.332 | 11.317 | 11.245 | 11.357 | 11.386 | 0.995 | 0.994 | 0.988 |
| x64 2 EPYC 7763 | 18.581 | 18.450 | 18.486 | 17.752 | 18.441 | 1.008 | 1.000 | 1.002 |
| x64 3 Xeon 6975P-C | 7.358 | 7.604 | 7.494 | 8.193 | 7.017 | 1.049 | 1.084 | 1.068 |

Median of first-start host ratios, with identical valid rounds across
arms per cell. **The workflow failed**: EPYC 7763 single After restart,
round 7 (zero-based), reported 50,001 completions for 50,000 timed sends.
That client binned completions by finish time and latency by send time; do
not change its count or claim a duplicate response. Exclude that round
for all arms. 79 single, 80 burst and 80 HTTP paired rounds remained;
all 320 HTTP windows checked 4,000 requests each. Restarts diagnose
spread; they are not extra hosts or a choice of faster result.

| After divided by | ARM Before | ARM present | ARM Tokio | x64 Before | x64 present | x64 Tokio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Burst CPU | 0.989 | **1.090** | **1.044** | 0.999 | 0.996 | 1.000 |
| Burst p99 | 0.990 | 1.007 | 0.914 | 0.994 | **1.177** | 0.913 |
| Single CPU | 0.993 | 0.992 | 1.005 | 1.003 | 0.948 | 1.011 |
| Single p99, before duplicate test | 0.989 | 0.981 | 0.991 | 0.941 | 0.869 | 1.066 |
| HTTP/1.1 CPU | 0.997 | 0.924 | 0.851 | 0.992 | 0.932 | 0.645 |
| HTTP/1.1 p99 | 0.990 | 1.012 | 1.012 | 0.997 | 0.999 | 0.988 |
| HTTP/1.1 requests/s (higher better) | 1.002 | 1.005 | 0.996 | 0.999 | 0.993 | 1.012 |

**No clean non-regression result.** The Xeon single p99 went from 39.4 µs
Before to **143.35 / 114.8 µs** After, versus 31.35 / 29.15 present and
34.05 Tokio. Single CPU was 1.038× Before there, 1.095× Tokio; ARM 1 was
1.043× Tokio. EPYC 9V45 burst p99 rose 40.3→60.0 / 51.6 µs. Don't erase
these observations because the medians look better. With the [single-tail
vote](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/docs/task-core-swap-checks.md#single-arrival-p99-votes-for-attempt-2),
all five ARM pairs agree within 1.10 (median 0.977× present), **no** x64
pair does: After disagrees on 1 and 3, present on 2. Neither stratum has
enough votes. The pilot cannot distinguish a change in the Xeon wake path
from run-to-run variation or attribute it to any one edit. HTTP CPU and
p99 stayed within 1.03× Before and rates above 0.98× Before on each host.

**Held help survived this sample.** Across 24 After windows (4,800 blocks),
no losses. Worst held p99 for two CPUs / one / half quota: ARM64
2.008 / 1.990 / 1.526 ms, x64 1.993 / 1.984 / 1.524 ms. All half-quota
runs throttled. Every disabled-help plant on both shared arms reached at
least 45.99 ms median. Present was a negative comparison (93–101 ms held
p99), not the 3 ms target. One window per host and placement is not a
latency guarantee. Reject the package. Individual edits remain experiments:
no separate timing here establishes which helped or hurt. No limit change,
freeze, paid run or replacement approval.

## Paired results

[Free run 53246932689](https://github.com/mkusaka/ritsu/actions/runs/53246932689)
checked out `a7284b60` on all five hosts. The experiment built `8e048a96`
with Rust 1.101.0, Linux 7.0.0-1020-azure, perf 7.0.14. Server CPUs 0–1,
client 2–3, one thread per core. All 350 timing and 150 diagnostic rows
had 50,000 replies, close sends ≥79.9% and launch p99 ≤49.5 µs. Keep the
five `tokio-gap-ubuntu-24.04-arm-*` artifacts including environment,
binary hashes, `samples.jsonl`, traces and PMU receipts.

CPU µs per checked reply. Within each host take the median of the five
rounds separately for each repeat, then average the two. `clock`/`off`
are **one binary**, with the clock override unset/set to off. All other
trials change one thing from `stock`. Bottom row: median absolute difference
between duplicate medians, not an error bar.

| Host | Tokio | Stock | Clock | Off | Late ring | Aligned | Inline LSE |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 V3 | 6.524 | 6.967 | 6.949 | 6.860 | 6.954 | 6.760 | 6.740 |
| 2 N2 | 10.734 | 11.865 | 11.888 | 11.656 | 11.449 | 11.654 | 11.353 |
| 3 N2 | 11.843 | 12.835 | 12.883 | 12.589 | 12.704 | 12.685 | 12.585 |
| 4 V3 | 6.623 | 7.053 | 7.091 | 6.952 | 7.080 | 6.873 | 6.876 |
| 5 N2 | 11.878 | 12.495 | 12.592 | 12.268 | 12.847 | 12.548 | 12.404 |
| Duplicate spread | 0.067 | 0.081 | 0.043 | 0.033 | 0.295 | 0.078 | 0.016 |

Take differences, ratios and shares **on each host first**. Stock minus
Tokio was +0.618 µs (+0.430 to +1.131), or +6.78% (+5.20 to +10.53%).
Stock reply p99 was 2.55 µs lower (2.05–4.20 lower). This is not held p99.

| Isolated saving | CPU µs/reply (range) | Points of Tokio CPU | Share of stock gap credited | Decision |
| --- | ---: | ---: | ---: | --- |
| Regular looks (`clock − off`) | 0.232 (0.090 to 0.323) | 2.16 | 29.6% | Real cost of observing and helping blocked workers, not removable within the promise |
| Delay ring (`stock − late`) | 0.012 (−0.352 to 0.416) | 0.19 | none | Direction reverses; fails mechanism check |
| Align readiness (`stock − aligned`) | 0.180 (−0.053 to 0.211) | 1.97 | none | Fewer refills, but not a consistent CPU saving |
| Inline LSE (`stock − lse`) | 0.226 (0.091 to 0.512) | 2.68 | 41.3% in isolation | Real one-sided build saving, not an explanation of the whole scheduler difference |

For each row divide the saving by Tokio for points, by stock minus Tokio
for share. Medians of ratios need not equal ratios of medians. **Do not
add the two shares.** Lookout work uses atomics too. The original run did
not combine clock and LSE or target both engines; the [matched follow-up](#equal-arm64-targeting)
addresses the latter. The clock contrast estimates the policy price
(28.3% of its own native-build gap); its native build differs from stock by
+0.038 µs (−0.017 to +0.096). The no-look residual is +0.391 µs or 5.14%
over Tokio. With help intact the best resolved intervention leaves **58.7%
of the stock gap** unremoved, +0.526 µs or 4.43% over Tokio. The fraction
explained jointly and the specific lines responsible remain unknown.

## What the counters locate

All split PMU captures reported 100% scheduled. Per reply, medians of
two-run host averages; deltas are separately paired. The median user share
of stock's **1,325 extra cycles** (1,155–2,624) is **66.7%** (51.8–97.0%).
User CPI was 1.97 vs 1.67; kernel CPI 1.068 vs 1.065. This is not just more
instructions. With regular looks off, user cycles still exceeded Tokio by
920 (740–1,135), despite 131 fewer user instructions; kernel delta −19
(−57 to +859). These PMU runs include startup and are not the timing runs.

| Per reply | Tokio | Stock | Paired stock − Tokio |
| --- | ---: | ---: | ---: |
| User / kernel cycles | 5,079 / 27,848 | 6,044 / 28,329 | +1,219 / +465 |
| User / kernel instructions | 3,209 / 26,142 | 3,195 / 26,277 | −42 / +237 |
| User / kernel µs from 100 Hz ticks | 1.8 / 8.1 | 1.9 / 9.9 | +0.3 / +0.3 |
| Context switches, untraced window | 0.4084 | 0.4290 | +0.0204 |
| Syscalls, traced process | 4.189 | 4.359 | +0.227 |
| `recvfrom` / `sendto` | 2.003 / 1.001 | 2.003 / 1.001 | <0.001 / <0.001 |
| `epoll_pwait` / `futex` under strace | 0.415 / 0.758 | 0.699 / 0.644 | +0.284 / +0.028 |
| Epoll returns / empty returns without strace | 0.438 / 0.01165 | 0.426 / 0.00008 | −0.008 / −0.0116 |
| Raw events per epoll return | 2.312 | 2.358 | +0.046 |
| Echo polls / polls without an answer | 1.0011 / 0.0012 | 1.0012 / 0.0013 | ≈0 / ≈0 |
| Ordinary search passes / empty | 1.005 / 0.610 | 1.025 / 0.636 | +0.014 / +0.046 |
| Tasks stolen | 0.364 | 0.323 | −0.023 |
| Worker rings **per burst** | 1.050 | 1.031 | −0.019 |

One tick is 0.2 µs/reply. User tick deltas range from −0.8 to +1.0 µs;
paired schedstat minus summed tick deltas range from −0.308 to +0.230 µs.
Prefer split cycles for mode. `strace` changes batching: the extra 0.284
epoll calls do **not** reproduce in the separate scheduler captures. Do not
charge them to the timing window. Even the paired futex sign varies (−0.162
to +0.045); subtracting aggregate columns would give the wrong median sign.
Both have about one private ring per burst (0.2035 vs 0.2073 per reply,
stock vs Tokio), with eventfd rings 0.0027 vs 0.0017. The kernel making
the first waiter runnable is outside those ring counts. Tokio additionally
denied 0.0126 searches/reply. Poll counters straddle a burst boundary:
49,995 productive polls per snapshot pair vs 50,000 client replies, not
evidence that five wakes were lost. Counted builds are not neutral observers.

### What moved and what did not

- **Clock.** Switches fell 0.0203/reply, leaving −0.0001 vs Tokio. The
  saving was 1.95% of native CPU, but just 243 paired PMU cycles (45–444),
  below the cycle prediction. The gate and event wait still run. The
  [held counterexample](help-cost.md#results) rules out turning off looks.
- **Early ring refuted as the main cost.** The control deferred 1.033 rings
  per burst; it did not remove them. Steals changed by +0.003/reply, failed
  queue try-locks by **+0.0009** from 0.019, user cycles by **+158** rather
  than −250 or better. CPU saved 0.18%, below duplicate spread. This tests
  the ring, not batching publication or hiding a task in a private slot.
- **Readiness.** Stock had 4.80 more L1D refills than Tokio (−1.54 to
  +13.69). Alignment removed 8.35 (4.54–12.81) and 282 user cycles at the
  median, yet host 5 lost CPU. Both V3s returned L2D counts (1.94 and 4.65
  fewer); N2 reported zero throughout, treated as unavailable. No sampled
  inter-core transfers. Do not spend padding on every socket on this evidence.
- **Atomic code generation.** All hosts advertised `atomics`. Stock and
  Tokio both contain outlined helpers. In the candidate-only `+lse` binary,
  disassembly matches for `casal` went 3→34, `ldsetal` 2→60, `ldclral` 2→43,
  `ldaddal` 2→23 and `swpal` 2→35. These are static, not execution counts.
  User instructions fell 323 (272–335) and user cycles 451 (199–527) per
  reply. CPU fell 2.52%, beating the 0–1% prediction. This changes lowering
  across one crate, not the SC contract. It does **not** show that Tokio
  avoids the same dispatch cost or that weaker orderings would help. A
  generic ARM64 binary cannot assume LSE. Even this asymmetric optimization
  was 1.033–1.063× Tokio. No portable repair met the burst prerequisite,
  so none of those four interventions advanced to a repair pilot.

### Price still open

For scale, to account for the
remaining **no-look user** excess alone would require the following prices.
These are break-even calculations, **not** measured costs. Divide each
host's no-look user-cycle gap by that host's stock counter rate (or rate
difference), then take the median. Stock is a proxy for event and work
rates, not a count of the no-look run. Do not add these alternatives.

| Unisolated difference | Extra cycles needed per occurrence | What the candidate retains |
| --- | ---: | --- |
| More empty searches | 19,673 per additional miss | Discover work before committing to sleep |
| Victim lock, haul, destination pop vs ring and direct run | 2,338 per stolen task, or 48,403 per failed queue try-lock alone | Visible movable work, remote pushes and checked ownership transfer |
| Driver role, gate, generation lookup and batch handling | 2,159 per epoll return | Reject stale events and relinquish role before arbitrary callbacks |
| Peer notification and return to sleep | 4,413 per requested worker ring | Sticky early wake and immediate access to spare work |
| FIFO vs LIFO, separate task rights/refs, readiness and buffer traffic | 919 per echo poll if charged to one of these alone | No private slot across callbacks, ordinary Arc lifetime, multiple waiters |
| Different global queue interval, cooperative budget, setup allocation/free | No per-reply global injection, budget exhaustion or task churn expected here; no isolated charge measured | Round-robin external work, bounded cooperative turns and connection reuse |

There were no material extra data calls, empty epolls, worker rings or steals
to multiply by a common unit cost. The kernel excess could be cost per operation,
not a call count. The [follow-up samples](#where-user-cycles-land) identify
hot helper families, not prices per call. Neither samples nor these timings
establish wake safety or a time bound.

## Counting the operations, before the second run

Use the merge `f3638d87` with the same pinned Tokio, toolchain, server,
workload, validity checks and CPU split. Compare five fresh free ARM64
jobs, not a historical Tokio number; hosted VMs cannot be reserved again.
Predict 50–80 RMW attempts/reply if 4–6 extra instructions per outlined
operation explain the 323. Refute that range by counting at the Rust
intrinsic wrappers, not by dividing two PMU readings. Count weak retries
and failed CAS once each, mutex acquisitions (including successful try and
condvar reentry) separately, and only explicit SeqCst loads. The mutex
RMWs are **already included**. Scope: Rust server including std, not C
libraries, kernel operations, relaxed feature detection or probe traffic.

[Collect](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/tokio_sites.py) two windows of 50,000 replies with sockets
held open through the stop barrier. A disposable copy of stable rust-src
reports operation and return PC before each RMW/SC load and on successful
Linux futex mutex acquisition. Resolve each PC with inline frames; retain
unattributed/shared sites. A planted failed CAS, failed and successful try,
normal lock, two unlocks and different load orders must reconcile. The
[probe](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/atomic_sites.c) changes schedules, so its integers describe
**that execution**, not a constant path length or the uninstrumented run.
The first source-line run measures Linux mutex wins, not the success of
custom driver claims. **Additional count-only control:** instrument the
success branches of Tokio's `util/try_lock.rs` and Ritsu's `Marks::try_role`
in disposable copies. Report those wins separately and in the all-lock
column. Do not add them again to RMWs or infer wins from calls into epoll.
Use complete three-arm rounds per host, not a pool of different builds.
Owner question for any reuse: accept the diagnostic-only C return-address
hook and foreign declaration? Neither goes in the runtime.

Rotate and reverse the two portable binaries, then the two **pairs** with
std rebuilt from official 1.101.0 sources (Cargo's unstable build-std
switch via bootstrap for these diagnostics only), generic and `+lse` for
all target crates. Five rounds, two starts per binary per round; compare
paired host medians as above. Predict a smaller but still >3% gap if the
candidate pays more for outlined atomics; a flat or wider paired gap
refutes that direction. In separate runs compare split PMU totals with
fixed-period `cycles:u` leaves on stock, native/off override and Tokio.
Predict at least half the prior excess in synchronization, readiness and
scheduling combined. Keep ambiguous callers separate; samples can locate
work but cannot assign stall cycles to an individual atomic.

Try only portable removals that preserve the wake, lifecycle, readiness
and callback rules. Expect fewer RMWs for a borrowed scheduling reference
and fewer reads from reusing a registration. A missed counterexample or
failed existing proof stops a change. Pilot the sum with the existing
shared controls on five ARM64 and three x64 jobs. Require CPU ≤1.03×
Tokio on burst, no other regressions, no lost help and held p99 ≤3 ms;
keep the original replacement rules and report noise or misses. No timer
or lookout policy edit, weaker ordering, new runtime unsafe or freeze.

[Portable pilot](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/tokio_sum.py): ten rotated 10 s echo rounds,
including separate restarts of present and after for single-tail noise.
Use `single-5000-64` and `burst-5000-64`, serial closed HTTP/1.1 (64 B
up/down × 4,000, same Tokio client), one 200-block held run per placement
(two, one and half CPU; include the 40-block negative control). Report
ratios of host medians and hosts over the limit. Retain the [existing
rules](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/docs/task-core-swap-checks.md#rule-of-the-free-runners), including load,
plant and throttling validity. The smaller host and held sample counts
can find a problem, not certify a replacement. Report changes vs the
unmodified shared core separately from comparisons with present and Tokio.

### Portable changes under test

1. **Notify task.** Borrow the worker's `Shared` during a same-runtime
   schedule. `current()` already returns an owned `Rc<Current>` with an
   owning home, not a TLS borrow. Even immediate retirement after publication
   cannot end that borrow. Check the shared allocation, **not** worker
   number or home (a moved task may have a different home). Foreign and
   non-worker wakes still clone the target home. This removes one Arc
   increment and decrement per local schedule, not the reference transferred
   to the queue. A two-runtime regression rejects borrowing from any worker.
   This is not a borrowed `Context` waker: safe `Waker::from` consumes an
   Arc; an escaping clone must independently outlive the poll. The separate [round-three borrow](#poll-reference) was not in this pilot.
2. **Socket loop.** Keep the `&Place` from the first successful `OnceLock`
   lookup. It lives for the whole shared borrow. Only the cold path needs
   `place()` after WouldBlock; another poll could have registered meanwhile.
   Preserve promotion, retry, ticket and fresh-read checks. This removes
   a repeated lookup, **not** an RMW or a second slab lock. The scalar
   adapter now returns a place reference, not a unit presence marker.
3. **Socket loop.** Start `NothingLeft` with the exact word the operation
   observed. The first attempt is always a full SC CAS, not an unconditional
   clear. On failure, use its SC failure value in the same retry loop:
   changed waiter bits are preserved and a changed generation refuses the
   clear. Keep the existing <2²⁷ intervening edges assumption. No extra
   read on success; a changed generation can cost one failed CAS instead
   of a load. Retain the wrong-generation and refresh-after-empty controls.
4. **Back to sleep.** On the single-park route `park` ends the role,
   records `keep` (a local field, no callback) and returns to `leave`,
   whose first operation clears the sleeper bit. Do not clear the same bit
   twice. A racing claimant can still set a sticky token. When the worker
   itself can loop before `leave`, keep the early `stay_awake` so that
   it leaves instead of parking again. No change to the lookout, timers,
   attendance, handoffs or SC orders. Publication and withdrawal of spare
   work and clearing the searching bit already test their masks first;
   an early observation cannot replace the final claim.
5. **Steal and poll.** Use the existing relaxed queued-length hint only
   to skip a speculative pop with no requeue or retirement. A stale zero
   can send a worker to search. A successful steal enqueues under the
   destination lock and refreshes its hints. Otherwise `has_work` still
   checks under the lock after publishing the sleep bit, or sees local
   pinned work and does not sleep. Later publishers must still tell the
   sleeper. A one-worker regression plants a stale zero with the worker
   already in a poll and help disabled. Keep the actual transfer visible:
   eliding the destination lock by carrying the first task into the next
   iteration would hide work across event delivery and user wakers.

**Not removed:** the event-wait gate protects the interval in which the
lookout can rely on the driver to cover an alarm. The sleep gate must be
entered before the park CAS and left before callbacks. Fusing them across
an event batch would either span callbacks or move a boundary shared with
alarm registration. Neither is justified by an echo count; timer and lookout
attendance work belongs to the separate sleep investigation.

### Checks on the removals

Each edit is a separate commit. On stable macOS ARM64, use `cargo +stable
test --locked -p ritsu-core-proto` with the named tests. Run the named
Verus targets via `scripts/run-proofs.py` and their wrong-edit controls.
Counts below are test cases or verifier results including generated items,
not degrees of concurrent coverage.

| Commit | Evidence and negative control |
| --- | --- |
| `dcd0a655` local borrow | 116 library, 24 runtime, 5 call-Loom, 3 runtime-Loom, 8 task-Loom, 4 offer-Shuttle and 30 runtime-Shuttle passed. Dropping runtime identity in a disposable copy failed `a_foreign_worker_cannot_lend_its_runtime_to_a_wake`. |
| `6cfb0219` registration | `proofs/source_attempt.rs` 23 verified. `scripts/readiness-proof.py` rejected skipping the fresh attempt on a cached miss. 11 source, 6 readiness, 4 readiness-check and 21 socket tests passed. |
| `5962ba86` clear | `proofs/readiness.rs` 131 verified. Same tests passed. The controls also rejected treating failed CAS as success, using the current generation or refreshing after observing empty. |
| `d846aab8` direct return | `proofs/watch.rs` 206 verified; `scripts/duty-proof.py` rejected omitting the single-park final clear. 5 call-Loom, 13 lookout, 4 offer-Shuttle, 3 runtime-Loom and 14 shutdown passed. |
| `dee4cf9d` speculative pop | Queue proof reused with identical inputs; `scripts/{queue-proof,gapclose-control,duty-proof}.py` passed. 117 library, 24 runtime, 5 call-Loom, 3 runtime-Loom, 4 offer-Shuttle, 30 runtime-Shuttle, 14 shutdown, 9 shutdown-Shuttle, 8 counter tests and 1 turn-count test passed. Skipping the locked recheck in a disposable copy timed out in `a_stale_empty_hint_cannot_authorize_sleep`. |

The first library run with counters failed the process-total assertion
(40,011 polls vs 40,000). `metrics::observations` passed alone; run the
ordinary concurrent suites without global counters. No expectation changed.
The proofs cover their stated transitions and scalar adapters. They do not
prove `Arc`, `OnceLock`, OS scheduling, bounded progress or an absence of
races throughout the runtime. Loom and Shuttle exercise selected executions.
No runtime unsafe block or weakened ordering was added.

## Before measuring

At `8e048a96` the question is **why the shared candidate costs more than
Tokio**, not whether stealing beats fixed assignment. Five 64-byte echoes
per millisecond, round-robin over 64 TCP connections on loopback. The
[clock sweep](help-cost.md) found 1.049× Tokio even without periodic help.
The [placement experiment](task-core-sticky.md) and the [earlier count
run](https://github.com/mkusaka/ritsu/blob/0b61fab5/docs/task-core-arm-burst.md)
argue against charging every steal a migration, allocation or context switch.
This revision already reuses the haul. No timer, limit or default change.

### Follow one reply

Read the [server](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/baseline/src/bin/server.rs), [worker](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/crates/ritsu-core-proto/src/runtime.rs),
[duty](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/crates/ritsu-core-proto/src/duty.rs), [driver](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/crates/ritsu-core-proto/src/driver.rs),
[readiness](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/crates/ritsu-core-proto/src/readiness.rs) and [task](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/crates/ritsu-core-proto/src/task.rs)
against the **baseline** lockfile's Tokio 1.55.0 (`5fb19a83`), Mio 1.2.6
and rustix 1.1.7. The table describes Linux release, two workers, shared
queue for events, no background work. Predictions are priors in **extra
cycles per reply** at the earlier ~35k cycles, not measurements or additive
bounds. A line shared by writers is a candidate for traffic, not evidence
of a transfer.

| Step | Shared candidate | Tokio 1.55.0 | Prediction and what the difference buys |
| --- | --- | --- | --- |
| Idle | After empty local pop and offer search, enter lookout gate, publish asleep bit, recheck own queue and advertised peers. One worker claims the role; another can sleep privately. | After local/global miss and steal attempt, join locked sleeper stack. Last searcher checks for work again. Try-lock driver or sleep privately. | +100–350 for gate, queue rechecks and role. Rechecks close the publication race. |
| First packet | Kernel wakes one event waiter. Edge-triggered shared epoll, rustix `epoll_pwait` for ordinary waits here, capacity 128. Busy look after 64 turns or 50 µs if role free. | Same single driver, Mio `epoll_wait` (Linux ARM64 `epoll_pwait`), capacity 1,024. Also try a zero-time driver turn every 61 ticks. | Capacity ~0: only five requests. Extra zero polls could cost tens of cycles; frequent looks bound service behind short polls. |
| Resolve edge | Release role before callbacks. Drain batch under sources mutex, validate slab slot and generation. Per-side SC u32 CAS updates edge and READY/WAITING, lock waiter table when needed, detach wakers before calls. | Token points to `ScheduledIo`, registration lifetime protected by deferred release. Packed readiness/tick AcqRel update, Acquire reads. Lock waiter list, wake after unlocking, driver still held. | +100–400 for lookup, second word and line ownership. Stale-event rejection, both directions and multiple waiters. |
| Notify task | Wake consumes Arc; SC OR QUEUED, only first idle wake enqueues. Current worker locks movable FIFO, writes relaxed length hints on unlock. At length two, publish spare and call immediately. | AcqRel CAS on state including refs. Worker puts non-yield wake in private LIFO slot, displaced task goes to FIFO. While parker is out, delay peer notification until batch end, then check for >1. Eager driver handoff off. | +300–700 if the thief arrives while the owner is still writing the queue. Immediate help even if the next callback blocks; no private slot across callbacks. |
| Search and recruit | SC offered bitmap, SC searching and asleep masks. Do not call if a searcher is observed; mark target before claiming lowest sleeper. Independent empty workers can scan offers; no half-pool cap. | SC packed idle counters including `fetch_add(0)` before notifying. Wake most recent sleeper when none searching. Admit steal scans below half the pool (one here; test and increment separate); random first victim. Last searcher leaving can notify. | ±100 at two workers. Bitmap avoids scanning empty queues; count denied scans separately. |
| Unpark | Per-worker SC token CAS/swap, route using seat. Private mutex/condvar (Linux futex wait/wake); event waiter gets `write` to eventfd. Early token need not ring. | SC parker CAS/swap, same condvar handshake or Mio eventfd `write` for the driver. Driver itself returns on readiness, not a second unpark. | ±150 if both actually wake one peer per burst. A notification, syscall and scheduled thread are different counts. |
| Steal and poll | Oldest ceil(remaining/2), cap 32; victim mutex, reusable vector, destination mutex, pop again. Withdraw last offer under lock. No global injection queue; outside tasks distributed round-robin. | FIFO ring of 256, half spills on overflow. Acquire head/tail, Release publish, AcqRel/Acquire head CAS. Take ceil(visible/2), at most 128, run one directly. Slot not stealable. Check global first initially every 61 ticks, then 200 µs / smoothed poll cost clamped to 2–127; also on local miss. | +100–400 for lock and publication traffic despite similar totals stolen. Locked queue also accepts remote pushes. Global interval ~0 with persistent tasks. |
| Task storage | Arc counts plus Rust-layout header (home Arc, slot u32, pinned/seated bits, optional limit), separate u32 rights, stage and join waker. Fat runnable. Box future/output above 2 KiB. | 128-byte aligned C-layout cell on ARM64: state/ref word, injection link, vtable, owner ID and scheduling metadata; scheduler, ID, stage, then cold links/join waker. Thin notification. Large release future boxed above 16 KiB. | +50–300 if ref and poll words move separately. Independent accounting and no custom Arc. Both allocate task and frame at connection setup, not per reply. |
| Run | SC load and weak CAS for Begin, Arc clone for context waker, SC AND clears RUNNING on Pending. Fresh cooperative budget 64. | Acquire state load and AcqRel/Acquire transitions, borrowed raw waker. Up to three consecutive LIFO follow-ons share budget 128. | +50–200 for references, ~0 for budget on this echo. Neither interrupts a blocking poll. |
| Socket loop | Read full frame, set byte zero, write, try read again; WouldBlock clears same edge, install cloned waker with readiness recheck. | Same application loop and TCP_NODELAY, clear matching readiness tick on WouldBlock, register and recheck. | ~0 call delta if both do two receives and one send. Different placement can still change kernel cost. |
| Back to sleep | Offer remaining work before polling, search and re-arm. Separate adaptive lookout (1/10 ms and short 750/150 µs checks), worker patrol including overdue post-nap checks. | No equivalent regular blocked-poll rescue. | +400–1,000 for observation and induced work. Off cannot keep 3 ms held help. |
| Lifetime and written lines | Both workers can write queue mutex/data, hints, offered line, sleep/search marks, seat token, private bell, gate and per-connection readiness, Arc counts, stage and frame. Workers, seats, bells and offer storage separately 128-aligned. | Both can write ring head/data, idle counts and sleeper lock, parker, readiness and task state; cell and `ScheduledIo` aligned to 128. | No steady task allocation/free predicted. Last Arc (relaxed increments, Release decrement and final Acquire) or Tokio ref drop (AcqRel) can free on a different worker; the fixture exits without timing shutdown. |

[Tokio source](https://github.com/tokio-rs/tokio/tree/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime):
`scheduler/multi_thread/{worker,idle,park,queue,stats}`, `task/{core,state,harness}`,
`io/{driver,scheduled_io}`. The read-only clone at `a5f315c9` says 1.55.1.
Its multi-thread scheduler, runtime task code and net sources compare equal;
it changes io_uring setup, registration-list pointer access, the separate
cached blocking parker and histogram code. Do not substitute it for the pin.
On LSE-capable ARM64, SC RMW and AcqRel RMW can both use acquire-release
LSE instructions; SC does not imply a full fence per update. Check CPU
`atomics` and disassembly for outlined helpers vs inline CAS/LDSET/LDCLR/LDADD.
Neither counts transfers or identifies a hot line.

### Four interventions and rejection rules

1. Replay [only the periodic override](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/help_cost.py) against its
   own native setting, not a different build. Expect 1–4% less CPU with
   regular looks off, not parity. Keep the unmodified candidate too.
2. Favourite: the early bell exposes the FIFO to a thief mid-delivery.
   In a disposable echo-only build keep offers, claims and token changes,
   delay only the physical ring to the end of delivery. Predict ≥1% saving,
   fewer contended locks and ≥250 fewer user cycles. Try to refute it:
   require recorded deferrals, compare against same-binary noise and check
   for fewer steals or wakes instead. A foreign callback could block before
   a ring, so this control cannot ship, even if the echo runs cleanly.
3. Align only readiness to 128 like Tokio. Predict 0–1% saving, fewer L1D
   refills if neighbours matter. This costs memory; it cannot prevent true
   sharing of a connection.
4. Compile only the candidate crate with `+lse` on capable hosts. Predict
   0–1% saving and fewer user instructions, not a change in ordering. Test
   whether this instead explains ≥1%; do not assume every CPU has LSE.

Use five free ARM64 jobs, Rust 1.101.0, two physical server CPUs disjoint
from the client. Five rotated rounds with each timing arm twice, reversed
second pass, 500 ms warmup then 10 s. Keep 50,000 replies and
`small_load_ok` (including launch p99 ≤100 µs and ≥75% close sends).
Use ≥4 complete common rounds per host and ≥3 hosts; otherwise label partial.
Average duplicate medians per host, pair there and report median and range
across hosts. Call a saving resolved only if positive on every qualified host,
larger at the median than the median absolute duplicate spread of both arms
and supported by the mechanism check. Missing a size prediction is not an
adoption rule. Report isolated effects, not their sum or a transfer count.
A repair needs the existing echo limits against **both** controls, no lost
wake and held p99 ≤3 ms, plus the cross-architecture pilot. These controls
cannot qualify a replacement.

Reproduce with `gh workflow run prototype.yml --ref exp/tokio-burst-gap -f
'groups=[]' -f checks=false -f replacement_pilot=tokio-gap`. The
[collector](https://github.com/mkusaka/ritsu/blob/9881c4d6e35e77e2037f236dd13ac5bbf844dc7eb921875d7c5c126583461db5/perf/tokio_gap.py) archives the pinned base and instruments
only a disposable copy of the locked Tokio crate. `--check` checks the
fixture builds without timing (not the Linux-only paths or LSE wrapper).
Keep both copies of each control. `time` uses window deltas in schedstat ns,
process user/kernel ticks and summed per-thread context switches. Ticks
can alias with millisecond bursts. Use two separate runs per count tool:
500 ms warmup for instrumented `counters` snapshots, none for server-only
whole-process `perf stat` and `strace -f -c` (includes startup). Use only
fully scheduled PMU events. ARM PMUv3 raw 03/17 count L1D/L2D refills, not
cache-to-cache transfers. Check the absolute change in instructions before
attributing an effect to LSE. Never rank timings from count builds or traces.
A failed shape or count stays in the artifact, not the matched medians.

`r`/`t` counters 0–7 are epoll returns, zero-event returns, raw events,
admitted ordinary search passes, empty passes, stolen tasks, eventfd and
private worker rings. Slot 8 is Ritsu failed queue try-locks or Tokio denied
searches, 9 is deferred rings. Echo `empty` counts polls without reaching
`answer`, not the final WouldBlock of a productive poll. Wake counts are
rings requested after a parked token, not kernel wake successes. Counters
can perturb races. The first local fixture check rejected combining two
crates' distinct line types; snapshots now return plain integer arrays.
