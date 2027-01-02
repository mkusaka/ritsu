# Diagnosing performance in Ritsu

Start by reproducing the slow **cell**, not by changing the scheduler. Use
untraced runs to judge the regression and separate diagnostic runs to explain
it. The linked reports own the measurements, commands and receipts; the
[decision log](decisions.md) owns the verdicts. The moving core is not the
default; a pilot on it is not a result on released Ritsu.

## Order of work

1. **Define the cell and limit.** Record the revision, official stable compiler,
   lockfile, workload (arrival shape, rate, connections, payload and workers),
   host CPU model, topology, affinity and quota. Choose the baseline, unit
   (e.g. server CPU per checked reply, client p99 or held-work p99), adoption
   limit and minimum valid pairs before dispatch. Check reply count, progress,
   launch lag and client headroom. See the [replacement screen](task-core-swap-checks.md#stage-1-attempt-1-no-replacement)
   for an example, not limits to import into another workload.
2. **Run the same binary twice.** Give identical executables separate labels
   and process starts. Rotate arms, pair rounds within each host, then report
   host medians, range and model. If duplicates cross the limit, report the
   uncertainty and repeat as predeclared; do not subtract the spread, discard
   a model or rescore a miss. [Xeon duplicate control](single-tail.md#same-executable-different-window).
3. **Find where.** Start with untraced server CPU and client latency. Split CPU
   into user/kernel and by thread (worker, peer, lookout, reactor); a whole
   process count can include the client. For latency, find the waiting interval:
   notification to runnable, runnable to running, or running to poll/reply.
   A wake request, syscall, scheduler activation and productive poll are
   different events. [Wake counts](cost-map.md#after-rest-what-to-count-before-changing-the-scheduler),
   [joined wake trace](single-tail.md#where-the-time-went).
4. **Predict, then change one thing.** Name a mechanism, its expected change
   in a counter and in the outcome, and what would refute it. Keep a native
   control from the same build if possible. Use a disposable intervention if
   necessary; a diagnostic that breaks a promise cannot ship.
   [Fixed-build help sweep](help-cost.md#predictions-fixed-before-dispatch).
5. **Try to refute it.** Check the predicted mechanism as well as the timing
   and try an adverse cell. Use separate windows for counts, traces and
   uninstrumented outcomes. Check blocked polls, foreign timers and wake
   safety when changing attendance or publication. Report lost, unsupported
   or invalid samples, not zeros or favorable subsets. [Self-wait trial](https://github.com/mkusaka/ritsu/blob/353112903f773b96d241fd5ce613a0067c5d4b3cf5facabb99836a046378645b/docs/sleep-floor.md#six-host-results).
6. **Decide and record.** A missed prediction is not the same as a failed
   adoption limit. Record what changed, what did not and what remains unknown.
   Distinguish measured results on the implementation, controlled replicas,
   tests and proofs. A count can bound work without bounding time.
   Follow the [contributor process](../CONTRIBUTING.md#how-we-make-design-decisions).

## Pick a tool for the question

| Tool | Use it to see | It cannot show / traps here | Repository entry point |
| --- | --- | --- | --- |
| ir-assert | Check a narrow LLVM IR question such as a call or panic in a wrapper. | Rejected as a gate: it misses atomics as a distinct cost (locked add passed as plain add) and an indirect call passed the no-call check. Line counts can shrink when code moves behind a call; it checks a different build. | [Recorded trial, no maintained invocation](zero-cost-checks.md#the-trial); use `scripts/same-code.sh` for a manual emitted-code comparison, checking inlining on both sides. |
| Callgrind | Find executed user instructions and call edges when you suspect extra work. Compare per-operation slopes; sum self costs, not inclusive totals. | No kernel work, atomic latency, contention or native timing; Valgrind changes schedules. Inlining can move a cost between rows. Only four stable cells have a gate; echo does not. | `python3 perf/cost-map.py --compare BASE HEAD`; [map and workflow](cost-map.md), [counts limits](zero-cost-checks.md). |
| `perf record` with symbols | Locate on-CPU leaves and call stacks when CPU is high. Keep the matching optimized executable with symbols/unwind data and kernel symbols; report unresolved stacks and lost samples. | Samples do not measure sleep or price one atomic; truncated or unsymbolized stacks leave unattributed CPU. In the [serial-sleep trial](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/serial-sleep-cost.md#results), ARM64 sampling failed even though jobs were green. | `python3 perf/h2.py --native --profile`; [H2 CPU-clock recipe](http2-measure.md#server-cpu-attribution-criteria-before-dispatch) uses DWARF stacks. |
| `perf stat` | Compare cycles, instructions and cycles per instruction (CPI); split by `:u` and `:k`. Use software switch counts or schedstat as a fallback, not as cycle counts. | Free runners vary: the [sticky control](task-core-sticky.md#control-readout) got no x86 hardware counts; the [burst trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#what-the-counters-locate) got ARM64 cycles/instructions and L1D refills (raw `03`), L2D refills (raw `17`) on V3 but not N2. Check each host and use fully scheduled events; refills are not cache-to-cache transfers. Counting support does not imply sampling support. | [Burst trial collector](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/perf/tokio_gap.py); probe with `perf stat -e cycles:u,cycles:k,instructions:u,instructions:k -- command`. |
| `strace` | Count calls (including failed calls) and identify the calling thread or wait primitive. | Changes batching; extra epoll calls under tracing did not reproduce in untraced scheduler counts in the [burst trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#what-the-counters-locate). A call count has no native CPU weight. | `strace -f -c`, via [perf/cost-map.py](../perf/cost-map.py); use the [wake-count replay](cost-map.md#after-rest-what-to-count-before-changing-the-scheduler) separately. |
| Role traces | Join registration, waiter, expiry and next poll by thread and operation. For p99, join `sched_waking`, `sched_wakeup`, switch-in and driver/user marks; validate with a planted delay. | Do not infer the actor from a role bit or impute missing joins. Tracing and marks perturb timing; guest events do not reveal physical CPU sleep or hypervisor delay. | [Single-tail trace dispatch](single-tail.md#before-tracing); [marked sleep trial collector](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/perf/sleep_attribution.py). |
| Allocation counts | Tell allocation churn from retained live blocks/bytes. Count setup, steady work and return from idle separately. | Rust global allocator counts are not RSS, all libc allocations or allocator time. A smaller idle footprint may move work to the next request. | `python3 perf/cost-map.py` (separate instrumented allocator run); [idle census and reuse](connection-memory.md), [gate inputs](../perf/baseline/limits.csv). |
| Intervention builds | Price a single proposed cause by removing it or changing how it is lowered. Check that the intended work actually moved. | A cheaper diagnostic may break help or portability. Effects can overlap; do not add isolated savings or treat a one-sided build as a fair product comparison. | [Help sweep results and receipt](help-cost.md#results), [burst trial controls and dispatch](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#four-interventions-and-rejection-rules). |

## Patterns worth checking first

- **Extra wakes per sleep.** In the [serial-sleep trial](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/serial-sleep-cost.md#who-did-the-work)
  (run 53241812542), the registering worker usually waited, expired the timer
  and repolled, though a peer woke on most marked native sleeps and did none
  of that work. Compare an already committed early wait with one that needs
  to be shortened. The [bare timed-wait trial](https://github.com/mkusaka/ritsu/blob/353112903f773b96d241fd5ce613a0067c5d4b3cf5facabb99836a046378645b/docs/sleep-floor.md#one-outstanding-sleep)
  (53248045086) is an isolated serial reference, not a floor per timer in a batch.
- **Outlined atomics; roughly the same instructions, higher CPI.** In the
  [ARM64 burst trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#what-the-counters-locate)
  (53246932689), most excess cycles were in user space despite nearly equal
  user instruction counts. Disassemble the linked release binary for helpers
  versus inline LSE; the candidate-only LSE build saved CPU without changing
  ordering. [Matching both engines including std](https://github.com/mkusaka/ritsu/blob/1916a8d8951740c9a7ae979527d38a922b4a4b0f5eb6fc6db8c346048a5e1c51/docs/tokio-burst-gap.md#equal-arm64-targeting)
  left 5.97% extra CPU. Count operations directly: the [trial probes](https://github.com/mkusaka/ritsu/blob/1916a8d8951740c9a7ae979527d38a922b4a4b0f5eb6fc6db8c346048a5e1c51/perf/atomic_sites.py)
  found about 41 RMWs per reply, not the 50–80 suggested by saved
  instructions ([run 53260464894](https://github.com/mkusaka/ritsu/actions/runs/53260464894)).
  A sampled helper includes the atomic, not just dispatch; it does not identify a caller.
- **Regular looks can be cheap relative to the miss.** The [fixed-build
  sweep](help-cost.md#results) (53232203980) left excess serial-sleep CPU and
  an ARM64 burst CPU floor with looks off. Price the observation separately
  from timer coverage, event waits and queue sharing; lengthening the period
  spends the blocked-poll help budget.
- **Host and CPU model matter.** On selected Xeon 6975P-C guests (53204926666),
  the slow single-arrival [wake path](single-tail.md#where-the-time-went) was
  mostly before the waiter was runnable. Start at `sched_waking`, not just
  `sched_wakeup`; count repeated use of one waiter. Do not dismiss real client
  p99 as noise. On ARM64, the [forced-worker-change replica](task-core-sticky.md#control-readout)
  (53207724339) found much smaller cycle costs on V3 than on N2. Count actual
  worker changes separately from steals and remote publications.
- **The client can set the ceiling.** More closed-loop connections can
  saturate the busiest client before the server. If replies pace the next
  requests, use a separately paced cell for latency at a fixed rate. Check
  arrival shape as well as achieved rate: the [baseline](baseline.md#limits-of-this-baseline)
  quantized sends into bursts. The [ARM64 depth calibration](task-core-swap-checks.md#arm64-depth-calibration)
  (53164316585, 53176872384) recovered valid control pairs with fewer
  connections and separate client cores, not a qualification of the candidate.

## What not to repeat unchanged

| Tried | Decision |
| --- | --- |
| Gate on ir-assert or exact machine-code equality | Use limits for four stable instruction counts instead; outlined work and unequal inlining mislead ([0183](decisions.md#decisions), run 52349752294). |
| Lengthen prototype patrol from 1 to 4 ms | Reject: activations moved in opposite directions by load and lookout returns did not fall ([0396](decisions.md#decisions), [count trial](cost-map.md#after-rest-what-to-count-before-changing-the-scheduler)). |
| Attribute ARM64 burst to moving connection state alone | Reject the explanation as sufficient: the replica missed the materiality prediction ([0484](decisions.md#decisions), run 53207724339). |
| Send burst wakes back to the previous worker without offering its singleton | Reject: a blocked callback can strand work ([0485](decisions.md#decisions), [counterexample](task-core-sticky.md#reject-the-split-without-a-local-offer)). |
| Send wakes back but offer the remaining local work | Reject: far fewer moves, still outside burst CPU limit ([0486](decisions.md#decisions), [paired pilot](task-core-sticky.md#fewer-moves-almost-the-same-cpu)). |
| Use one active lookout clock and a direct queue timeout | Reject: better sleep calls, but sleep CPU, HTTP calls and echo CPU missed ([0487](decisions.md#decisions), [screen](task-core-swap-checks.md#one-active-clock-results)). |
| Lengthen or disable periodic help | Reject: fixed 3 ms already took about 6 ms held; off still missed burst CPU ([0488](decisions.md#decisions), run 53232203980). |
| Defer all timer coverage to park | Trial rejection 0493: a foreign observer can block its poll and leave the timer late ([fixed trial decision](https://github.com/mkusaka/ritsu/blob/353112903f773b96d241fd5ce613a0067c5d4b3cf5facabb99836a046378645b/docs/decisions.md#decisions)). |
| Combine a checked self-wait and in-poll offers | Trial rejection 0494: saved serial CPU but missed concurrent sleep and echo ([fixed trial decision](https://github.com/mkusaka/ritsu/blob/353112903f773b96d241fd5ce613a0067c5d4b3cf5facabb99836a046378645b/docs/decisions.md#decisions)). |
| Keep the Xeon siblings runnable with idle-priority loops | Reject as a repair: p99 rose, and the loops competed for the server CPUs ([0454 on the trial branch](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/decisions.md), run 53204926666). |
| Pin the two workers to one logical CPU to avoid the Xeon cliff | Reject as a repair: CPU per reply rose and parallel capacity fell ([0454 on the trial branch](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/decisions.md), run 53209667828). |
| Ring peers only after delivery | Trial rejection 0493: below duplicate CPU spread, higher user cycles and can strand work behind a blocking callback ([fixed trial decision](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/decisions.md#decisions)). |
| Pad readiness records to 128 bytes | Trial rejection 0494: fewer L1D refills did not reliably save CPU ([fixed trial decision](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/decisions.md#decisions)). |
| Require inline LSE in the candidate | Trial rejection 0495: real saving, not portable and still over the CPU limit ([fixed trial decision](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/decisions.md#decisions)). |
| Treat fewer atomic operations as a burst repair | Reject the [five-edit trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#portable-changes-under-test) as a package: [pilot 53260469556](https://github.com/mkusaka/ritsu/actions/runs/53260469556) still used 1.044× Tokio on ARM64 and both Xeon single tails rose. Check duplicate starts, not only the instruction count. |
| Leave the second worker asleep while the first keeps up, to get one-worker CPU | [One ARM64 host](trials/active-workers.md#check): burst CPU 0.70 / 0.75× moving, but p99 at 1,000 connections 1.059× (limit 1.05) and closed-loop CPU 1.040× Tokio. Refuted; the p99 source is not traced. |
| Read a pinned control as the price of staying on one worker | [Check placement first](trials/delayed-rescue.md#plan): pinning on the `accept` worker gave one worker 84–100% of sends in six of ten traced 64-connection windows (1,000 connections stayed near even). Millisecond rescue rules also fire at most about 0.05 times per 1,000 replies on that load, so they cannot repair imbalance. |
| Reclaim burst CPU by preferring the last worker or reducing exclusive visits | Do not repeat [0486](task-core-sticky.md#fewer-moves-almost-the-same-cpu): 80% fewer worker changes saved only 0.6% CPU. [Reject both queue cuts](tokio-burst-gap.md#round-five-fewer-visits-still-over-budget): on one N2, pruning inspections cost 1.111× / 1.152× present at 64 / 1,000. Adding selection during transfer removed 31% of visits but cost 1.090× / 1.155× present (1.028× / 1.053× Tokio). Held p99 ≤2.004 ms and ≤2.106 calls/sleep for both. Count visits and RMW attempts separately; the fastest control had the most attempts. |

The [owner queue trial](tokio-burst-gap.md#which-end-is-contested) trades
owner RMWs for SC fences. Count exclusive visits separately from atomic
instructions; neither number measures the cost of a preempted visitor.
For [idle](tokio-burst-gap.md#idle-cuts), distinguish attendance, sleep
claims and token delivery. A queue entry is not a park notification.
Separate [poll references](tokio-burst-gap.md#poll-reference) from escaping
clones: removing the latter would change ownership, not just cost.
For an LSE-only application fleet see [the two-build deployment](tokio-burst-gap.md#direct-lse);
keep generic controls and prebuilt std distinct. Count [paced completions](tokio-burst-gap.md#launch-cohort)
by send cohort through drain, not by finish time.
Discard timing from [a guard rejected by Miri](core-park-proof.md#queue-ownership)
even if the memory-order checks passed. In a queue trial, include a
[third contender](core-park-proof.md#queue-ownership): owner versus thief
alone misses two waiters repeatedly yielding to each other. Count the
retry gate and abandoned claims separately from completed batch visits.
[Unrestricted retries](tokio-burst-gap.md#unrestricted-retry-pilot) used
1.119× present ARM64 burst CPU despite beating the operation prediction.
[Serializing retries](tokio-burst-gap.md#round-three-counts) took only
0.016 extra mutex acquisitions per reply but left 3.976 SC fences.
Reject the [combined trial](tokio-burst-gap.md#serialized-retry-pilot):
26.97 RMWs versus Tokio's 28.10 did not buy CPU parity (1.050× Tokio,
1.115× present on ARM64). Check the number of exclusive visits and the
Xeon tail separately; one Xeon voted 5.54× present and another could not vote.

For [paced ARM64 bursts](tokio-burst-gap.md#round-four-where-the-cpu-goes),
count **thread migration**, **worker changes per socket** and **CPU changes
per socket** separately. Moving and Tokio both changed workers on about half
of successive replies. Moving paid 1,046 more user cycles at 64 connections
with 55 fewer instructions. Pinning saved 18.5% CPU but raised echo p99 24%
and held p99 to 100 ms. A pinned worker can still migrate. Count event-only
wakes separately from successful transfers, and never add off-CPU delay to
CPU. [Self shares](tokio-burst-gap.md#non-overlapping-self-samples) locate
costs, not removable savings: normalize to native CPU, keep signed offsets
and unresolved samples, and report how much the observer changed the run.

## Open questions

- Can the moving core avoid unnecessary peer wakes and still cover foreign
  alarms, concurrent sleepers and blocked callbacks? The [serial-sleep trial](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/serial-sleep-cost.md#coverage-and-disposition)
  did not close the CPU budget; the [self-wait trial follow-up](https://github.com/mkusaka/ritsu/blob/353112903f773b96d241fd5ce613a0067c5d4b3cf5facabb99836a046378645b/docs/sleep-parts.md)
  separates timerfd, help and counting changes.
- Which queue and gate operations account for the [mutex-shaped sample excess](https://github.com/mkusaka/ritsu/blob/1916a8d8951740c9a7ae979527d38a922b4a4b0f5eb6fc6db8c346048a5e1c51/docs/tokio-burst-gap.md#where-user-cycles-land)?
  Check driver coverage and callback boundaries before combining gates.
- Why are alternating waiters less exposed to the Xeon tail? The [same-binary
  worker-count intervention](single-tail.md#change-the-waiter-not-the-binary)
  (53209667828) reproduced the cliff without a moving task; it did not isolate
  the Linux/guest mechanism. The original miss stands.

## Keep this page true

Update this guide in the same commit as the performance trial's decision row,
including a miss or inconclusive result. Give every empirical claim a commit
or run receipt (directly or through the linked evidence); label unmerged facts
as trials and link to a fixed GitHub commit. Correct or delete stale lines.
Keep raw evidence in its report rather than pasting it here. The existing
`python3 scripts/decisions.py` checks tracked local links and headings; review
still checks whether a trial is represented and supports the claim.
