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
   Follow the [contributor process](../CONTRIBUTING.md#how-we-make-design-decisions)
   and name the [guard](finding-guards.md) that can detect a recurrence, or
   say why none fits.

## Pick a tool for the question

| Tool | Use it to see | It cannot show / traps here | Repository entry point |
| --- | --- | --- | --- |
| ir-assert | Check a narrow LLVM IR question such as a call or panic in a wrapper. | Rejected as a gate: it misses atomics as a distinct cost (locked add passed as plain add) and an indirect call passed the no-call check. Line counts can shrink when code moves behind a call; it checks a different build. | [Recorded trial, no maintained invocation](zero-cost-checks.md#the-trial); use `scripts/same-code.sh` for a manual emitted-code comparison, checking inlining on both sides. |
| External release-artifact screen | Locate a concrete allocator, panic, lock or outlined-atomic witness, even behind a direct call or in an inline frame. | On-demand only: an unresolved callee means unknown, stack needs complete compiler metadata, and static RMW sites do not count executions. Both stdio trials were dropped: the read path had no demonstrated runtime gain and generic stdout/stderr dispatch grew code. | [Trial, controls and replay](static-cost-checks.md). |
| Callgrind | Find executed user instructions and call edges when you suspect extra work. Compare per-operation slopes; sum self costs, not inclusive totals. | No kernel work, atomic latency, contention or native timing; Valgrind changes schedules. Inlining can move a cost between rows. Only four stable cells have a gate; echo does not. | `python3 perf/cost-map.py --compare BASE HEAD`; [map and workflow](cost-map.md), [counts limits](zero-cost-checks.md). |
| `perf record` with symbols | Locate on-CPU leaves and call stacks when CPU is high. Keep the matching optimized executable with symbols/unwind data and kernel symbols; report unresolved stacks and lost samples. | Samples do not measure sleep or price one atomic; truncated or unsymbolized stacks leave unattributed CPU. In the [serial-sleep trial](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/serial-sleep-cost.md#results), ARM64 sampling failed even though jobs were green. | `python3 perf/h2.py --native --profile`; [H2 CPU-clock recipe](http2-measure.md#server-cpu-attribution-criteria-before-dispatch) uses DWARF stacks. |
| `perf stat` | Compare cycles, instructions and cycles per instruction (CPI); split by `:u` and `:k`. Use software switch counts or schedstat as a fallback, not as cycle counts. | Free runners vary: the [sticky control](task-core-sticky.md#control-readout) got no x86 hardware counts; the [burst trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#what-the-counters-locate) got ARM64 cycles/instructions and L1D refills (raw `03`), L2D refills (raw `17`) on V3 but not N2. Check each host and use fully scheduled events; refills are not cache-to-cache transfers. Counting support does not imply sampling support. | [Burst trial collector](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/perf/tokio_gap.py); probe with `perf stat -e cycles:u,cycles:k,instructions:u,instructions:k -- command`. |
| `strace` | Count calls (including failed calls) and identify the calling thread or wait primitive. | Changes batching; extra epoll calls under tracing did not reproduce in untraced scheduler counts in the [burst trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#what-the-counters-locate). A call count has no native CPU weight. | `strace -f -c`, via [perf/cost-map.py](../perf/cost-map.py); use the [wake-count replay](cost-map.md#after-rest-what-to-count-before-changing-the-scheduler) separately. |
| Role traces | Join registration, waiter, expiry and next poll by thread and operation. For p99, join `sched_waking`, `sched_wakeup`, switch-in and driver/user marks; validate with a planted delay. | Do not infer the actor from a role bit or impute missing joins. Tracing and marks perturb timing; guest events do not reveal physical CPU sleep or hypervisor delay. | [Single-tail trace dispatch](single-tail.md#before-tracing); [marked sleep trial collector](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/perf/sleep_attribution.py). |
| Allocation counts | Tell allocation churn from retained live blocks/bytes. Count setup, steady work and return from idle separately. | Rust global allocator counts are not RSS, all libc allocations or allocator time. A smaller idle footprint may move work to the next request. | `python3 perf/cost-map.py` (separate instrumented allocator run); [idle census and reuse](connection-memory.md), [gate inputs](../perf/baseline/limits.csv). |
| Intervention builds | Price a single proposed cause by removing it or changing how it is lowered. Check that the intended work actually moved. | A cheaper diagnostic may break help or portability. Effects can overlap; do not add isolated savings or treat a one-sided build as a fair product comparison. | [Help sweep results and receipt](help-cost.md#results), [burst trial controls and dispatch](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#four-interventions-and-rejection-rules). |

## Patterns worth checking first

- **Check who is actually waiting.** A cancelled minimum can survive into a
  blocking callback. [The gate regression](sleep-gate.md#alarm-coverage)
  lost a 20 ms timer for a second even with an idle worker. Test cancellation
  and a later registration before trusting a reduction in wake calls.

- **Extra wakes per sleep.** In the [serial-sleep trial](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/serial-sleep-cost.md#who-did-the-work)
  (run 53241812542), the registering worker usually waited, expired the timer
  and repolled, though a peer woke on most marked native sleeps and did none
  of that work. Compare an already committed early wait with one that needs
  to be shortened. The [bare timed-wait trial](https://github.com/mkusaka/ritsu/blob/353112903f773b96d241fd5ce613a0067c5d4b3cf5facabb99836a046378645b/docs/sleep-floor.md#one-outstanding-sleep)
  (53248045086) is an isolated serial reference, not a floor per timer in a batch.
- **Separate timer coverage from timeout slack.** In the [self-wait trial](sleep-parts.md#clock-choice)
  ([x86-64](https://github.com/mkusaka/ritsu/actions/runs/53259751497),
  [ARM64](https://github.com/mkusaka/ritsu/actions/runs/53264424632)), one
  timerfd arm recovered about 49 µs serial p99 but cost CPU at 100 sleepers.
  Count a warmed population [between markers](https://github.com/mkusaka/ritsu/blob/a7f9cd7622e7a9ee8036b8195a881f4246ff45aaf4e42a8ccbf92530372c9ab2/perf/sleep_parts.py)
  and require progress from every task: subtracting two startup waves gave
  nonpositive counts. A sampled atomic helper without its caller cannot price
  the queue, wake or timer store separately.
- **Outlined atomics; roughly the same instructions, higher CPI.** In the
  [ARM64 burst trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#what-the-counters-locate)
  (53246932689), most excess cycles were in user space despite nearly equal
  user instruction counts. Disassemble the linked release binary for helpers
  versus inline LSE; the candidate-only LSE build saved CPU without changing
  ordering. It does not tell which site stalled or what equally targeting Tokio buys.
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
| Defer all timer coverage to park | Reject: a foreign observer can block its poll and leave the timer late ([Decision 0523](decisions.md#decisions), [counterexample](sleep-floor.md#two-rules-and-their-breaking-schedules)). |
| Combine a checked self-wait and in-poll offers | Reject: saved serial CPU but missed concurrent sleep and echo ([Decision 0524](decisions.md#decisions), run 53248045086). |
| Combine self wait with timerfd and broader singleton offers | Trial rejection [Decision 0530](decisions.md#decisions): recovered short p99 and passed held help but missed concurrent CPU and burst echo ([parts](sleep-parts.md#echo-attribution), [tested protocol](https://github.com/mkusaka/ritsu/blob/a7f9cd7622e7a9ee8036b8195a881f4246ff45aaf4e42a8ccbf92530372c9ab2/crates/ritsu-core-proto/src/runtime/self_wait.rs)). |
| Remove singleton wake offers to recover burst CPU | Reject: the three old burst crossings did not replicate, neither reversal beat duplicate spread and a forwarding callback can block ([trial](sleep-gate.md#burst-and-depth), [fixture](https://github.com/mkusaka/ritsu/blob/063c068136888a3728328df71f8ec0eb321c324a97aa22d553802cd4c1fdefa9/perf/sleep_gate.py)). |
| Fold recognized timer offers or notify the lookout after unlocking | Reject: [run 53303791574](sleep-wakes.md#paired-results) found 1.003 / .710× candidate futex calls for batching and 1.499 / 1.090× for late notification. An apparently empty wake can still supply the event waiter. Preserve alarm and forwarded-wake coverage. |
| Count every futex as a worker call | Reject: [3,018 WAKE entries](sleep-wakes.md#first-attribution-and-breaking-schedules) included 1,427 mutex releases and 646 lookout notifications. Join condition notifications to syscall results and next work, not just the syscall name. Keep [39c8cbef as the comparison base](sleep-gate.md#candidate-base-only), not a replacement. |
| Group timers for 20 µs after firing, pin sleepers or combine both | Reject: grouping increased CPU on 10/10 hosts; pinning saved ARM CPU but lost p99 even with grouping. Count futex calls and voluntary switches, not only timerfd arms ([trial](sleep-gate.md#one-and-a-hundred), run 53279594123). |
| Keep the Xeon siblings runnable with idle-priority loops | Reject as a repair: p99 rose, and the loops competed for the server CPUs ([0454 on the trial branch](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/decisions.md), run 53204926666). |
| Pin the two workers to one logical CPU to avoid the Xeon cliff | Reject as a repair: CPU per reply rose and parallel capacity fell ([0454 on the trial branch](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/decisions.md), run 53209667828). |
| Ring peers only after delivery | Trial rejection 0493: below duplicate CPU spread, higher user cycles and can strand work behind a blocking callback ([fixed trial decision](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/decisions.md#decisions)). |
| Pad readiness records to 128 bytes | Trial rejection 0494: fewer L1D refills did not reliably save CPU ([fixed trial decision](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/decisions.md#decisions)). |
| Require inline LSE in the candidate | Trial rejection 0495: real saving, not portable and still over the CPU limit ([fixed trial decision](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/decisions.md#decisions)). |
| Raise the Rust floor for slice splitting or per-function size optimization | Neither source trial qualified: an isolated x86-64 scan improved, but HTTP/1 duplicate spread obscured whole-request effects and the size attribute grew `.text` on both hosts ([compiler-only control and source trials](rust-version.md#results), run 53270926783). |

## Open questions

- Can the [detached cancellation saving](sleep-parts.md#concurrent-counts-and-cost)
  stand alone? [Run 53285148498](sleep-gate.md#ten-thousand-and-the-timer-stores)
  found mutex and duty-mark sites, not their dynamic share: ARM sampling
  failed and most x86 stacks were empty. Validate stack coverage before
  pricing insertion vs contention. Preserve foreign alarm and forwarding help.
- How much of the ARM64 burst residual survives symmetric LSE builds, and
  where does it run? Use separate symbolized samples and portable one-change
  controls from the [burst trial plan](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#counting-the-operations-before-the-second-run).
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
