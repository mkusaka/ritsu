# Where the ARM64 burst CPU went

**The excess is not attributed yet.** Attempt 1 on `a7e91fa6` used 12.6%
more server CPU per reply than present Ritsu and 9.3% more than Tokio in
`burst-5000-64`. The corresponding x86-64 cell passed. Keep the present
core and measure the three unchanged arms before changing recruitment.

## Recount of the existing runs

For each host in the [ARM64](https://github.com/mkusaka/ritsu/actions/runs/53153153164)
and [x86-64](https://github.com/mkusaka/ritsu/actions/runs/53153147703) timing
artifacts, take the candidate and control medians over the same accepted
rounds (`small_load_ok` in [`replacement_judge.py`](../perf/replacement_judge.py)).
Then take the median paired gap over the ten hosts. Values are CPU µs/reply.
The gap is not the difference of the two cross-host medians.

| Architecture | Candidate / control | Paired gap (host range) | Saving needed for 1.03× |
| --- | --- | ---: | ---: |
| ARM64 | 1.126 / present | +1.339 (+1.063 to +1.811) | 1.016 |
| ARM64 | 1.093 / Tokio | +1.060 (+0.430 to +1.530) | 0.714 |
| x86-64 | 0.984 / present | −0.175 (−0.770 to +0.709) | none |
| x86-64 | 1.003 / Tokio | +0.030 (−0.141 to +0.279) | none |

The independent [six-host count run](https://github.com/mkusaka/ritsu/actions/runs/53178130677)
has present and candidate but not Tokio. Below are medians of `value / replies`
from `samples.csv`, same cell. The kernel traces and scheduler-counter builds
are separate processes, not samples of the timing rounds above.

| Per reply | ARM64 present | ARM64 candidate | x86-64 present | x86-64 candidate |
| --- | ---: | ---: | ---: | ---: |
| Syscalls | 5.440 | 4.305 | 5.441 | 4.428 |
| Futex calls, all operations | <0.001 | 0.541 | <0.001 | 0.775 |
| Context switches | 0.4314 | 0.4293 | 0.4239 | 0.4266 |
| OS thread CPU migrations | 0.00128 | 0.00108 | 0.00116 | 0.00124 |
| Tasks taken from another run queue | 0¹ | 0.3960 | 0¹ | 0.3967 |
| Polls on a different worker than their previous poll | 0¹ | 0.5040 | 0¹ | 0.4075 |
| Run-queue lock attempts / sampled as contended | — | 4.919 / 0.01842 | — | 4.962 / 0.00394 |
| Spare-work wake / ended without useful work | — | 0.20614 / 0.00154 | — | 0.20146 / 0.00126 |
| Lookout wakes / indefinite rests | — | 0.01990 / 0 | — | 0.02026 / 0 |

¹ Source, not a counter: the present server [pins each connection](../perf/baseline/src/bin/server.rs)
and the [runtime defaults to no stealing](../crates/ritsu/src/runtime/builder.rs).

Fewer total syscalls and no increase in switch count rule out *more calls
in total* or *more switches* as standalone explanations; cost per operation
can still differ. x86-64 has more futex calls and the same queue moves but
no CPU miss. What does differ is **previous-poll worker changes** (+0.097
per reply on ARM64) and **observed run-queue contention** (+0.0145 per reply,
4.7×). They point at where to look, not at a CPU model or a cache event.
A kernel futex wake returning zero means no waiter; a spare-work wake with
no useful work is a separate scheduler observation. Neither is a CPU idle
exit, and no OS thread migration measures a cache-line transfer.

For scale, assigning the entire ARM64 median gap to 0.541 added futex calls
would require 2.47 µs per call; assigning it to 0.396 queue moves would
require 3.38 µs per move. Assigning it just to the 0.00154 empty spare
wakes would require about 869 µs each. These are one-cause budgets, not
estimates, and cannot be added. **0 of 12.6 percentage points are assigned
by the counts; all 1.339 µs/reply remains unexplained.** User/kernel cycles
and instructions, kernel wake returns, CPU idle exits, cache transfers and
Tokio's corresponding counts are absent. On the three-host
[immediate-delivery pilot](task-core-swap-checks.md#counts-and-immediate-wake-pilot-after-attempt-1),
ARM64 stayed at 1.124× present, from 1.130× in the paired unchanged arm.
Calls rose by only 0.0037/reply; the ARM64 changes in moves per reply were
−0.0083, +0.0809 and −0.0657, from separate counted builds. This was not a
controlled reduction of moves. Do not repeat it as a burst fix.

The [first collector dispatch](https://github.com/mkusaka/ritsu/actions/runs/53191005270)
started all six jobs but qualified no samples: the new slim build omitted
the paced `multicore_client`. Build that exact client; do not change the
load or reuse the incomplete process counts. Its PMU probes exposed all
four events on three ARM64 and one x86-64 runner, which is a tool check,
not application data.

## Run the attribution before a scheduler pilot

On three native Linux hosts per architecture, with the same two workers,
disjoint physical server and client placement, stock product at `a7e91fa6`,
and official Rust 1.101.0, run:

```sh
python3 perf/replacement_pilot.py burst-cost --host "$HOST" --out "$EMPTY_RESULTS_DIR"
```

The free Prototype workflow's `replacement_pilot=burst-cost` dispatch
runs `HOST=1`, `2`, and `3` on each architecture. For manual runs record
the checkout, Rust, kernel, topology, `perf`, `strace` and Valgrind versions
beside `samples.csv`. Install profiling tools on Linux, not the development Mac. The collector rotates
present, Tokio and candidate in three 10 s untraced rounds before the
counter runs, then rotates those arms separately for each available tool. Require 50,000
checked replies, at least 75% close sends and launch p99 ≤100 µs. Keep
invalid or unsupported captures and their errors, but never use their
latency or rank the arms on traced timings.

- `threads` brackets the steady window using per-TID `/proc` user and
  kernel ticks and `schedstat` CPU time. Keep the worker/main/lookout
  breakdown and use the host's `SC_CLK_TCK`: on a 100 Hz host one tick is
  0.20 µs/reply at 50,000 replies. Compare the sum with untraced CPU time
  and report the tick and sampling residual. `cpu_idle_exits` counts
  completed cpuidle residencies on the selected CPUs, including activity
  unrelated to the server; an unavailable cpuidle driver is not zero.
- `perf` counts context switches and OS CPU migrations. `pmu` measures
  user and kernel cycles and instructions separately when supported. Do
  not compare incomplete or multiplexed events. If the user instruction
  event is absent, Callgrind counts *userspace* instructions in a separate
  execution; it changes scheduling, so treat it only as a direction check,
  not as a substitute for native cycles or kernel instructions. For cache
  transfers use `perf c2c` only where the PMU exposes sampled remote cache
  responses (for example SPE on supported ARM hosts); retain the event
  and sampling coverage. Do not substitute generic cache misses. If guest
  counters are missing, report the transfer count as unavailable. Separate
  `stacks` samples user and kernel cycles with call chains (or `cpu-clock`
  if cycles are unavailable). Scope the sample to the server process; do
  not attribute unresolved frames by their syscall name.
- `strace` counts syscalls and a separate per-thread futex trace counts
  wake returns of zero, positive and error (positive = wakes minus zeros
  and errors). Neither measures kernel CPU. Candidate `scheduler` reports
  `empty_spare`, queue moves, changed poll worker and worker wake causes.
  The separately built Tokio 1.55.0 metrics server reports stolen tasks
  and worker park exits; a Tokio steal count is not a count of every
  changed poll worker. The patch is applied only to an archived stock
  benchmark fixture, not to a product or timing build.

For each host divide by checked replies and use paired candidate-minus-control
user/kernel times, not a product of unrelated count and latency medians.
Report the user and kernel differences as fractions of the contemporaneous
CPU gap and include the residual; kernel activity outside the server's
threads will not be in this split. Split out the dedicated lookout by
thread. To assign time to wake, transfer, or lock paths within those
buckets, need native samples on those paths or a matched intervention;
otherwise those shares stay unassigned. Check whether the ARM64 contention
and changed-poll-worker signals recur at comparable placement before
interpreting the architecture difference.

## Native readout

The [retry](https://github.com/mkusaka/ritsu/actions/runs/53192406584) ran
on three ARM64 (two Neoverse V3, one N2) and three x86-64 hosts. All six
checkout receipts matched `f31b6baf`. Three timing rounds per arm and host
checked 50,000 replies each. Median paired CPU ratios (candidate/present,
candidate/Tokio) were **1.080 / 1.040 on ARM64** and **0.997 / 0.996 on
x86-64**. The corresponding ARM64 gaps were +0.922 and +0.459 µs/reply.
This is a reproduction of the direction, not another measurement of the
original 12.6% or a stage verdict.

| ARM64 count per reply (three host medians) | Present | Candidate | Tokio |
| --- | ---: | ---: | ---: |
| Userspace cycles | 5,067 | 6,466 | 5,593 |
| Kernel cycles | 28,163 | 30,426 | 29,448 |
| Userspace instructions | 3,542 | 3,109 | 3,260 |
| Kernel instructions | 27,690 | 26,570 | 26,152 |
| Context switches | 0.471 | 0.429 | 0.408 |
| All futex calls | <0.001 | 0.605 | 0.760 |
| Futex wakes / found no waiter | <0.001 / 0 | 0.234 / 0.0167 | 0.369 / 0.0641 |
| Tasks moved by a steal | 0 (pinned) | 0.378 | 0.387 |
| Runtime spare wake ending without useful work | — | 0.0041 | — |
| CPU idle exits (guest) | unavailable | unavailable | unavailable |

Pair the deltas within each host before combining them. The candidate
added a median **3,071 cycles/reply vs present** and **1,830 vs Tokio**.
The median *within-host fractions* in userspace are 44% (38–77%) and 74%
(38–101%); the rest is kernel. The median deltas vs present are +1,399
user and +1,684 kernel cycles, despite −433 user and −1,145 kernel
instructions. These medians do not sum across independently aggregated
columns. Cycles per instruction increased on both sides, not instruction
volume. `schedstat` puts the extra time on the two workers: the lookout
used 0.038–0.104 µs/reply, at most 0.0234 more than present's reactor on
a matched host. The per-thread user/kernel ticks do **not** corroborate a
precise split: at 5 kHz the charge depended on tick phase, sometimes
reporting zero user ticks for an active worker. Use the split PMU counts
for the execution modes and `schedstat` for thread totals.

One x86-64 host exposed the PMU: against present the candidate saved 983
user and 2,058 kernel cycles/reply. The two other x86-64 hosts have no
matched fallback instruction result (Callgrind emitted an empty candidate
file on each; the two controls returned counts). All three x86-64 hosts
placed the server on SMT siblings; ARM64 used two physical cores. ARM64
still had more sampled contended queue locks (0.0179 vs 0.00544 per reply)
and worker changes (0.502 vs 0.466). These results do not separate
placement from architecture; cache-transfer counts were not available in
this run. Syscall, migration and wake counts are not time shares. Tokio's
0.796 worker park exits/reply are not CPU idle exits. One x86-64 host
reported CPU idle residencies; the other five had no cpuidle breakdown.

The steal-stack lower estimates were 294/524/585 user cycles/reply
(3/4/4 classified samples), against material-cause thresholds of
768/757/915 total cycles/reply. There is no sufficiently tight upper
bound: unresolved frames and non-sampled allocator/lock work can exceed
the difference. Kernel symbols or call chains were incomplete for most
ARM64 kernel sample weight; the private bell could not be separated from
other futex users. The candidate had fewer zero-waiter futex wakes than
Tokio. That argues against extra empty wakes, but neither refutes nor
supports the private bell as a material CPU cost. Keep it off the pilot.
The repeat splits cycles by execution mode, but **none of the original
12.6 percentage points can be assigned to a specific path**. Use the
allocation-removal intervention first and leave residual costs open.

## Three designs, recorded before their pilots

[Present Ritsu](https://github.com/mkusaka/ritsu/blob/a7e91fa6/crates/ritsu/src/runtime.rs#L591-L619)
wakes the inbox owner; its optional recruitment wakes one idle peer only
for an unstarted movable job. [Tokio 1.55.0](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/idle.rs.html)
chooses one parked worker when none is searching; when it stops searching,
the last searcher can notify another. [Go 1.27.3](https://github.com/golang/go/blob/go1.27.3/src/runtime/proc.go)
`wakep` starts one new spinner when none exists, `resetspinning` hands
on that duty, and `injectglist` can start several for a known runnable list.
The candidate [already suppresses another call during search](../crates/ritsu-core-proto/src/duty.rs).
Changing only the call inside delivery or for the thief has already failed
to reduce calls; the higher threshold sent blocked-worker p99 past 7 ms
([0438](decisions.md#decisions)). Go's preemption is not available for an
arbitrary Rust poll. Tokio's [steal](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/queue.rs.html)
and Go's `runqgrab` also move work into existing storage rather than allocate
an intermediate batch while taking it.

The independent review proposed the first two designs. A material path
must be able to account for at least a quarter of the paired excess (about
0.335 CPU µs/reply at the attempt 1 gap). Before interpreting the stacks:

1. **Reuse a worker-local steal buffer.** The stock `take_half` collects
   into a new heap `Vec` under the victim mutex; the destination extends
   its queue and frees that vector before turning around and locking to
   pop. Reserve the reusable buffer outside the victim lock, take the
   same oldest half into it, and drain into the destination. Preserve
   last-offer withdrawal, both lock boundaries and notification order.
   Predict at least 0.15 fewer server allocation operations per ARM64
   burst reply, no more than 0.03 change in moves/reply, and no lost work.
   Refute the whole steal/haul path as a material cause if the upper
   estimate of its sampled cycles (including allocator and victim mutex
   slow paths) is below a quarter of the paired excess cycles. Reuse still
   removes an allocation in the critical section even if it does not
   close the CPU gap. Expect unchanged help and single-arrival behavior;
   one-worker depth cannot steal, and larger custom hauls must reserve
   before retaking the victim lock. Touch the queue multiset and in-flight
   transfer proof, not the wake or alarm protocol.
2. **Conditionally use the descriptor-backed private bell on Linux.**
   Replace only helper condvar wait/ring with the sticky descriptor bell
   and token recheck; leave event-role ownership, the offer and the nap
   clock alone. Refute as material if the upper estimate of *kernel*
   private-bell futex wait/wake cycles is below a quarter of the paired
   gap. Identify the bell by stack or call address; all futex calls,
   zero-return wakes and idle exits are not substitutes. If supported,
   first require at least 0.25 fewer futex calls/reply and a corresponding
   increase in private eventfd/epoll activity. Reject if CPU or help
   worsens or descriptor use breaks startup limits. Expect little change
   in both single cells and none in one-worker depth except startup
   resources. Recheck seat/token routing, signal durability, Linux
   deadline handling, park and shutdown models; do not change the first
   alarm or the shared event queue.
3. **Try a single take on the
ordinary search of an offered queue with at most four movable tasks.**
The worker that received the burst already pops its first task before the
call. Leave the remaining tasks visible and offerable; change only how
much the ordinary thief takes. Do not cap the patrol/blocked-turn rescue,
leveling or larger steals. Before a run: predict at least 0.10 fewer moves
and 0.05 fewer changes of poll worker per ARM64 burst reply, with at most
0.05 additional run-queue lock attempts per reply. If repeated searches
eat the saving, drop it. Even a reduction of 0.10 moves would need to save
about 10 µs per avoided move to close the observed gap to present on its
own. Do not try this if attribution points away from transfer cost.

- **Help:** The last movable task remains stealable, and the fast call
  and post-nap patrol still run. A thinner first steal could lengthen a
  series behind a blocked owner. Lose no short tasks; held p99 must be at
  most 3 ms on each pilot host. Record first and series help as well.
- **Singles and depth:** Expect almost no activation in either single
  cell; check both, especially the prior x86-64 64-connection p99 miss.
  The calibrated one-worker depth cells cannot exercise this path. Recheck
  both if built, but keep multi-worker depth open: shallow repeated trips
  may increase queue locks even at high load. No new runtime setting.
- **Proof boundary:** Review the run-queue take/refinement, task ownership
  and [publish/park/help cut](core-park-proof.md#one-task-behind-a-blocked-turn).
  Preserve offer visibility until the queue empties and prove a partial
  take refines the same unique ownership transfer. Keep delivery, alarms,
  wake tokens and the watcher clock unchanged. Use a negative control
  that drops the last visible task; exercise the held and nap tests.

For a report-only pilot use three hosts on each architecture, present,
Tokio, unchanged candidate and the trial, with five rotated 10 s rounds
and at least four valid common rounds per host. Include both burst and
both single cells plus held help. A candidate is worth a full screen only
if the predicted count changes hold and the paired host medians reach the
existing 1.03 CPU and 1.10 single-p99 bounds without a held miss. The pilot
cannot qualify the replacement. The pre-dispatch collector check was
local. The failed dispatch had no accepted workload samples.

## Reuse pilot

The [six-host pilot](https://github.com/mkusaka/ritsu/actions/runs/53198742094)
used `05686e68`; the product change is `881d4b47`. All six receipts matched.
ARM64 had five common rounds per cell and host. One x86-64 host lost three
`burst-5000` rounds and one `burst-5000-64` round to client launch p99
above 100 µs. The former cell has only two qualifying hosts on x86-64 and
no pilot verdict; the latter still has three. Both single cells have all
three hosts. The failed job still recorded its valid comparisons and help.

| Architecture and cell | CPU vs present / Tokio | CPU vs unchanged | Single p99 vs present |
| --- | ---: | ---: | ---: |
| ARM64 `burst-5000` | 1.103 / 1.050 | 0.988 | — |
| ARM64 `burst-5000-64` | 1.145 / 1.052 | 0.993 | — |
| ARM64 `single-5000` | 0.937 / 0.995 | 0.998 | 0.963 |
| ARM64 `single-5000-64` | 0.959 / 1.004 | 0.994 | 0.981 |
| x86-64 `burst-5000` (two hosts) | 0.942 / 1.002 | 1.010 | — |
| x86-64 `burst-5000-64` | 0.973 / 0.998 | 1.002 | — |
| x86-64 `single-5000` | 0.950 / 0.995 | 1.003 | 1.142 |
| x86-64 `single-5000-64` | 0.969 / 1.001 | 0.973 | 1.062 |

Separate allocator-instrumented runs saw ARM64 allocation operations
fall from 0.33326 to 0.00018/reply and x86-64 from 0.39642 to 0.00016.
The ARM64 paired move change was −0.0057/reply (−0.0099 to +0.0057).
This clears the count prediction, not the CPU prediction: the ARM64
64-connection CPU ratio to unchanged was 0.993 (0.981–1.006). That does
not account for the original gap. All held tasks ran and trial held p99
was at most 2.000 ms; ARM64 first-help median was 11.553 → 11.930 ms and
series 1.057 → 1.055 ms. One ARM64 host had about 61 ms first-help p99 in
both arms. The x86-64 `single-5000` p99 missed the limit against present;
relative to unchanged its host ratios were 0.528–1.126 (median 1.015).
Keep the lock-allocation patch separately reviewable, but do not select it
as a replacement or claim that single-arrival latency is settled. Depth
was not run; the one-worker case would not exercise stealing.

## One-task pilot and recommendation

The [six-host pilot](https://github.com/mkusaka/ritsu/actions/runs/53202580888)
used the same `05686e68` checkout but applied only the shallow ordinary
steal patch to stock, not the buffer reuse change. All six receipts matched;
each of 24 host-cell comparisons had five common four-arm rounds (120
in total). No help task was lost.

| Architecture and cell | CPU vs present / Tokio | CPU vs unchanged | Single p99 vs present |
| --- | ---: | ---: | ---: |
| ARM64 `burst-5000` | 1.106 / 1.033 | 0.990 | — |
| ARM64 `burst-5000-64` | 1.079 / 1.082 | 0.986 | — |
| ARM64 `single-5000` | 0.961 / 1.011 | 1.006 | 0.961 |
| ARM64 `single-5000-64` | 0.959 / 1.076 | 0.994 | 0.956 |
| x86-64 `burst-5000` | 0.942 / 0.998 | 0.999 | — |
| x86-64 `burst-5000-64` | 0.974 / 0.987 | 0.989 | — |
| x86-64 `single-5000` | 0.934 / 0.989 | 1.001 | 1.034 |
| x86-64 `single-5000-64` | 0.982 / 1.012 | 0.980 | 1.000 |

The ARM64 paired change was **+0.0214 moves/reply** (−0.0197 to +0.0532),
**+0.0058 changed poll workers/reply**, and −0.0003 run-queue lock attempts
per reply. The first two went in the wrong direction; a cap on the size of
one steal did not reduce total transfers across the burst. Held p99 was at
most 1.996 ms. ARM64 first and series medians were 11.127 → 11.035 ms and
1.055 → 1.056 ms. This rejects the count prediction, so it does not test
how much CPU a real reduction of moves would save. Do not take this patch.

**No design qualifies for another replacement attempt on this evidence.**
Keep `881d4b47` independently reviewable as a critical-section cleanup,
not a stage 1 remedy. Keep the current private bell until a symbolized
profile can attribute its kernel work; do not equate all futex activity
with private-bell work. To separate topology from architecture, the next
attribution needs comparable two-physical-core placement and enough
symbolized samples to bound the transfer and wake paths. No depth or paid
screen was run, and the load and help limits were unchanged.
