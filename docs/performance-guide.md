# Diagnosing performance in Ritsu

Start by reproducing the slow **cell**, not by changing the scheduler. Use
untraced runs to judge the regression and separate diagnostic runs to explain
it. Use the [trial board](trials/README.md) for open and running ideas and
[rejected trials](trials/README.md#rejected) to avoid repeating a failed design.
Trial pages own the measurements and receipts; the [decision log](decisions.md)
owns the verdicts. The moving core is not the
default; a pilot on it is not a result on released Ritsu.

## Order of work

1. **Define the cell and limit.** Record the revision, official stable compiler,
   lockfile, workload (arrival shape, rate, connections, payload and workers),
   host CPU model, topology, affinity and quota. Choose the baseline, unit
   (e.g. server CPU per checked reply, client p99 or held-work p99), adoption
   limit and minimum valid pairs before dispatch. Check reply count, progress,
   launch lag and client headroom. Use several hosts even for the first screen:
   [one host misled us twice](http2-cpu.md). If a replay's calibration error is
   as large as the predicted miss, leave it open and improve the calibration.
   See the [replacement screen](task-core-swap-checks.md#stage-1-attempt-1-no-replacement)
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
   Follow the [contributor process](way-of-working.md#take-one-question-from-idea-to-main)
   and name the [guard](finding-guards.md) that can detect a recurrence, or
   say why none fits.

## Pick a tool for the question

| Tool | Use it to see | It cannot show / traps here | Repository entry point |
| --- | --- | --- | --- |
| ir-assert | Check a narrow LLVM IR question such as a call or panic in a wrapper. | Rejected as a gate: it misses atomics as a distinct cost (locked add passed as plain add) and an indirect call passed the no-call check. Line counts can shrink when code moves behind a call; it checks a different build. | [Recorded trial, no maintained invocation](zero-cost-checks.md#the-trial); use `scripts/same-code.sh` for a manual emitted-code comparison, checking inlining on both sides. |
| `ir-debug` | Explain a release function's remaining work, async state and inlining, or compare it against another revision. | Statically emitted sites are not execution counts; the backend and linker can change what ultimately runs. | `python3 scripts/ir-debug.py PACKAGE::MODULE::ITEM --against REV`; [worked replay](ir-debug.md). |
| External release-artifact screen | Locate a concrete allocator, panic, lock or outlined-atomic witness, even behind a direct call or in an inline frame. | On-demand only: an unresolved callee means unknown, stack needs complete compiler metadata, and static RMW sites do not count executions. Both stdio trials were dropped: the read path had no demonstrated runtime gain and generic stdout/stderr dispatch grew code. | [Trial, controls and replay](static-cost-checks.md). |
| Callgrind | Find executed user instructions and call edges when you suspect extra work. Compare per-operation slopes; sum self costs, not inclusive totals. | No kernel work, atomic latency, contention or native timing; Valgrind changes schedules. Inlining can move a cost between rows. Native TCP echo instructions stay report-only. | `python3 perf/cost-map.py --compare BASE HEAD`; [map and workflow](cost-map.md), [fixed-window gate](zero-cost-checks.md#fixed-window-operation-costs). For listener-only work use the [plain `serve` line counts](one-server.md#count-and-replace-the-h1-request-entries), not the hand-served H1 reuse ledger. Diagnostic line counts do not reset either gate. |
| `perf record` with symbols | Locate on-CPU leaves and call stacks when CPU is high. Keep the matching optimized executable with symbols/unwind data and kernel symbols; report unresolved stacks and lost samples. | Samples do not measure sleep or price one atomic; truncated or unsymbolized stacks leave unattributed CPU. In the [serial-sleep trial](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/docs/serial-sleep-cost.md#results), ARM64 sampling failed even though jobs were green. | `python3 perf/h2.py --native --profile`; [H2 CPU-clock recipe](http2-measure.md#server-cpu-attribution-criteria-before-dispatch) uses DWARF stacks. |
| `prof-assert` (trial) | View validated self-share by thread and available privilege mode; compare revisions against duplicate launches. | Self share needs a resolved sampled address, not a caller stack. Caller rules still refuse bad unwinds. Mac scheduler capture is slow mode. Keep sampling advisory and exact counts for CI. | `python3 scripts/prof-assert.py workload --out target/profile-spawn spawn`; [rules, trials and limits](prof-assert.md). |
| `perf stat` | Compare cycles, instructions and cycles per instruction (CPI); split by `:u` and `:k`. Use software switch counts or schedstat as a fallback, not as cycle counts. | Free runners vary: the [sticky control](task-core-sticky.md#control-readout) got no x86 hardware counts; the [burst trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#what-the-counters-locate) got ARM64 cycles/instructions and L1D refills (raw `03`), L2D refills (raw `17`) on V3 but not N2. Check each host and use fully scheduled events; refills are not cache-to-cache transfers. Counting support does not imply sampling support. | [Burst trial collector](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/perf/tokio_gap.py); probe with `perf stat -e cycles:u,cycles:k,instructions:u,instructions:k -- command`. |
| Copy and clone source lints | Find a last-use clone or a copy of an already owned buffer. Review the caller and any required destructor or callback. | Clone spelling does not change refcount traffic. A large type or a nightly move warning does not say which memcpy survives linking or how often a path executes. | [Source tally](copy-lints.md#source-screen). |
| Linked copy-call probe | Count executed `memcpy` and `memmove` calls and requested bytes on a checked workload. | Link wrapping misses inline and private copies. Unknown callers stay unresolved, and probe timings are not product timings. | [Linux copy pilot and payload coverage](copy-lints.md#public-facade-copy-coverage). |
| Arc source probe in a diagnostic sysroot | Count clone adds and drop subtracts by site; locate candidate pairs for an intervention. | Equal before/after net counts can hide churn, and adjacent events on one allocation do not prove which handle was dropped. Do not time this build. | [Arc site pilot](copy-lints.md#arc-site-pilot), [test block assertion](copy-lints.md#block-assertion). |
| `strace` | Count calls (including failed calls) and identify the calling thread or wait primitive. | Changes batching; extra epoll calls under tracing did not reproduce in untraced scheduler counts in the [burst trial](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#what-the-counters-locate). A call count has no native CPU weight. | `strace -f -c`, via [perf/cost-map.py](../perf/cost-map.py); use the [wake-count replay](cost-map.md#after-rest-what-to-count-before-changing-the-scheduler) separately. |
| Fixed-window operation counts | Catch regressions in a completed, scripted operation and rank the functions that grew. | Calibrate per architecture on four hosted runners; qualify exact ARM64 heap and syscall counters independently of its instruction/RMW pair. Freeze the benchmark clock and report named library self costs separately; moving-core results remain diagnostic, not a latency or contention claim. Gungraun and iai-callgrind do not supply this calibration and acceptance flow. | `python3 perf/costgate.py check --base origin/main`; [calibration](zero-cost-checks.md#qualification-rule), [141 x86-64 and 95 ARM64 limits](zero-cost-checks.md#fixed-clock-requalification). |
| Role traces | Join registration, waiter, expiry and next poll by thread and operation. For p99, join `sched_waking`, `sched_wakeup`, switch-in and driver/user marks; validate with a planted delay. | Do not infer the actor from a role bit or impute missing joins. Tracing and marks perturb timing; guest events do not reveal physical CPU sleep or hypervisor delay. | [Single-tail trace dispatch](single-tail.md#before-tracing); [marked sleep trial collector](https://github.com/mkusaka/ritsu/blob/b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf/perf/sleep_attribution.py). |
| Runtime flight recorder | Separate time spent polling, ready for a worker, and suspended; find the longest individual poll and scheduling delay by timestamp. | Full recording did not qualify across both paced workloads and architectures. Sampling one task in ten passed the first screen but missed on two of three ARM64 HTTP hosts in the repair rerun, even with locks off. Use it for diagnosis, not as a CPU guarantee. A wait hint is not proof of a lost wake. The separately opt-in tracing bridge removed warmed allocations but has not qualified at 0.5 µs per span. | [Task timeline, Perfetto and paired CPU controls](runtime-debug.md). |
| Lock recording | Rank application locks by cumulative wait and distinguish holds across pending polls from expensive acquisition counts. Use the worker-local counters to see where runtime lock calls fall back to blocking. | Keep the switch off outside targeted captures: even after the repair skipped the shared suspension lookup for tasks with no observed holds, full ARM64 HTTP with locks cost 1.127–1.153× feature-off in the paced rerun. Never infer kernel sleeping from a failed `try_lock` or deadlock from an inversion. | [Lock report, controls and cost](runtime-debug.md#lock-recording). |
| Allocation counts | Tell allocation churn from retained live blocks/bytes. Count setup, steady work and return from idle separately. | Rust global allocator counts are not RSS, all libc allocations or allocator time. A smaller idle footprint may move work to the next request. | `python3 perf/cost-map.py` (separate instrumented allocator run); [scoped dev assertions](scopebudget.md), [idle census and reuse](connection-memory.md), [gate inputs](../perf/baseline/limits.csv). |
| Heap-site and poll-stack checks | Find a new allocation site in a warmed HTTP/1.1 request or worker spawn; sample how far measured protocol polls write into their worker stack. | Trace capture perturbs work. Optimized unwinding may omit inlined names. A painted watermark is a lower observation, not an upper bound or a worker stack setting. | [Memory assertions and reproduction](memory-assertions.md#heap-sites-on-hot-paths), [site inventory](../perf/baseline/heap-sites.csv). |
| Core-only build | Refuse ordinary heap APIs in shared wire rules before link time. | Coverage stops at the features and bodies actually compiled; this is not a runtime count or a guarantee for std callers. | [Bare-metal check and planted control](no-alloc-protocol.md#build-boundary). |
| Intervention builds | Price a single proposed cause by removing it or changing how it is lowered. Check that the intended work actually moved. | A cheaper diagnostic may break help or portability. Effects can overlap; do not add isolated savings or treat a one-sided build as a fair product comparison. | [Help sweep results and receipt](help-cost.md#results), [burst trial controls and dispatch](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/docs/tokio-burst-gap.md#four-interventions-and-rejection-rules). |

## Where the two cores spend CPU

The [ten largest self shares per arm](../perf/prof-assert/self-shares-x86_64.tsv)
are from 200,000 operations on one hosted Linux x86-64 runner ([capture](https://github.com/mkusaka/ritsu/actions/runs/53287986068), revision `0c26f4c6`).
The two leaders in all ten profiles were `_raw_spin_unlock_irqrestore` and
`finish_task_switch.isra.0`, in that order. Each pair below gives their
percentages of **whole-process CPU-clock** (user plus kernel). The separately
planned user-only catalog did not qualify. These are descriptive ranks,
not a causal attribution to locks or switches, or a cross-host speed claim.
In a VM, [interrupt re-enable can concentrate CPU-clock samples](prof-assert.md)
at the unlock site; do not count that share as lock contention.
[Advisory function budgets](zero-cost-checks.md#function-budgets-in-the-same-window)
reuse these windows when the operation total might hide movement between
functions. They are not a replacement gate or a source-level bound.

The pinned [costgate CSV](https://github.com/mkusaka/ritsu/blob/e3da1d8125df037ea75bf113491922a29f5cfaed70c0b7da01c11bd04c64a76a/perf/baseline/costgate.csv)
contains x86-64 Rust 1.101.0 minima from **different, instrumented 16-operation
windows** (H1 reuse uses a 32-minus-16 slope).

| Workload | Instructions / RMW: present → moving | Top two self shares: present → moving |
| --- | ---: | ---: |
| Spawn | 23,242 / 360 → 24,774 / 362 | 39.50%, 23.35% → 40.75%, 22.57% |
| Wake | 5,001 / 104 → 5,907 / 106 | 39.82%, 23.82% → 41.64%, 19.79% |
| H1 (gate: one field, reused) | 290,024 / 678 → 290,045 / 678 | 20.98%, 12.65% → 20.39%, 12.85% |
| H2 (gate: one stream) | 210,715 / 6 → 211,217 / 8 | 18.73%, 12.19% → 23.49%, 9.62% |
| WebSocket (gate: one message) | 320,386 / 104 → 321,076 / 106 | 21.92%, 13.26% → 23.95%, 12.64% |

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
  ordering. It does not tell which site stalled or what equally targeting Tokio buys.
  Record a [running LSE receipt](rust-version.md#scope-supported-builds-and-the-ci-receipt)
  from the plain and allocation-counting binaries on both revisions.
  `cost-map.py --compare` and [fixed-window `costgate compare`](zero-cost-checks.md#compare-revisions-without-updating-limits)
  use official Rust 1.100.0 for the ARM64 pair and refuse differing or unknown
  modes. The [native matrix](rust-version.md#native-matrix-results) found that
  old GNU name-based receipts could misread the slow path. Follow the actual
  helper call and verify its loaded byte against the branch taken. The
  qualified 1.101.0 limits are unchanged.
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
- **Reuse is not free when a connection parks.** Count a ready train and a
  forced idle poll separately. In the [HTTP/1.1 allocation trials](http1-allocations.md),
  safe handler and request-head reuse saved allocations on a train but the
  empty ownership state still made an idle connection larger. The fixed
  Content-Type change removed a 49-byte allocation even for serial text replies.
  The [hosted screen](trials/h1-content-type.md#round-4-2027-01-04) passed on both
  architectures, including empty replies. The text window used 1.9% less CPU
  per reply on both; paced p99 was near flat and some x86-64 duplicate ranges
  were wide. Check an unchanged reply path alongside the one that saves work.
- **The client can set the ceiling.** More closed-loop connections can
  saturate the busiest client before the server. If replies pace the next
  requests, use a separately paced cell for latency at a fixed rate. Check
  arrival shape as well as achieved rate: the [baseline](baseline.md#limits-of-this-baseline)
  quantized sends into bursts. The [ARM64 depth calibration](task-core-swap-checks.md#arm64-depth-calibration)
  (53164316585, 53176872384) recovered valid control pairs with fewer
  connections and separate client cores, not a qualification of the candidate.
- Inspect physical placement and model invalid rounds as well as timing spread.
  The [protocol control calibration](trials/protocol-control-headroom.md#round-1-2027-01-04)
  cleared only one of 39 placements. Resampling only valid rounds would
  overstate the power of the planned comparison. [Round 2](trials/protocol-control-headroom.md#round-2-2027-01-04)
  separates fixed-load cost and p99 from capacity. Meeting a schedule
  does not locate the throughput ceiling. Require a busy server as well
  as spare client CPU in a closed rate comparison. Even with that separation,
  reference spread ruled out otherwise complete ten-round hosts. Apply
  [0677](task-core-swap-checks.md#split-protocol-decision) per placement,
  not to a fleet median that can hide those hosts. The [longer-window repair](trials/protocol-control-headroom.md#round-3-2027-01-04)
  still lost every fresh HTTPS capacity round on one ARM64 host to the
  **Tokio** client. Check the busiest peer on every arm before attributing
  a rate difference to the server.

## Keep this page true

During Act, move any lasting lesson here. Put plans, trial states, rejected
variants and next ideas on the [trial board](trials/README.md) in the same
commit as the decision. Keep raw evidence on the trial page; link a revision
or run for empirical claims and say whether a result is from an unmerged trial.
`python3 scripts/decisions.py` checks local links and the board's page coverage;
review still checks whether the evidence supports the lesson.
