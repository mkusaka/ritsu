# Two workers on one CPU: locate the wait before changing the default

Keep the replacement gate closed. On ARM64 run [52845587334](https://github.com/mkusaka/ritsu/actions/runs/52845587334) (`9aa46c59`), the lazy prototype's p99 was **862 µs** across three host medians, **4.47×** the present core's **193 µs**. At half a CPU of cgroup bandwidth it was **0.94×** the present core; both arms then had about 50 ms of throttling per 100 ms period. The matched follow-up rejects every prototype arm on the one CPU without bandwidth throttling. In the recovered ARM64 trace, requests around the plain lazy arm's p99 spent **777 of 862 µs** waiting for the event worker to get CPU. This is an instrumented diagnosis, not a qualified replacement.

## Workload and screen

The quota workload pins both server workers to one logical CPU; the paced client runs on another physical core outside the quota cgroup. It sends checked 64-byte requests over 64 persistent TCP connections at 20,000/s, with at most one request in flight per connection. The busy task computes for about 100 µs of wall time, then cooperatively yields to its runtime, not the kernel. Present Ritsu puts this task on worker 0 and alternates connection owners. Tokio and the prototype can move the busy task. The half-CPU case additionally sets `cpu.max=50000 100000`; nonzero throttle deltas are mandatory there. CPU affinity does not impose the 50 ms off-period of a bandwidth quota.

| ARM64 host | Present p99 | Tokio p99 | Lazy p99 | Lazy/present | Present activations/s | Tokio activations/s | Lazy activations/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 193.0 µs | 211.5 µs | 845.8 µs | 4.38× | 17,561 | 14,423 | 2,226 |
| 2 | 190.0 µs | 208.4 µs | 862.2 µs | 4.54× | 17,782 | 14,994 | 2,231 |
| 3 | 210.4 µs | 200.2 µs | 862.2 µs | 4.10× | 17,313 | 15,340 | 2,221 |

Each host has five rounds. The affinity-only arms all use about 1,000 ms CPU/s at about 20,000 replies/s; the medians of the host p99.9s are 263.2, 240.1 and 981.0 µs. The lazy arm used about **448 µs CPU per recorded activation**, versus **57 µs** present and **67 µs** Tokio. These quotients include every server thread and are not kernel slice lengths or per-request waits. They justify looking at worker CPU ownership and wakeups, not attributing 448 µs of the tail to them. Some present-core rounds vary enough to matter; apply the replacement row's host validity rule before using a follow-up as a gate result.

Use one checkout, stable 1.101.0, the same pacer, rotating order, three hosts and five complete common rounds per host. Compare `ritsu`, `tokio`, `proto-lazy`, `proto-lazy-adaptive` (shared queue, adaptive lookout), `proto-lazy-shards` (own event queues, adaptive lookout) and `proto-lazy-yield` (trial). The first three scheduler contrasts distinguish ordinary lazy behavior, the sleeping-worker patrol, and event queue ownership; shards also use a longer lookout hold, so shards versus adaptive is not a pure one-variable comparison. Check unchanged reply identity/progress, useful throughput, client p99 launch lag ≤100 µs, reference interquartile spread ≤10%, placement, and actual throttle counters. The uninstrumented screen uses 10 s windows. For either quota cell reject a candidate with p99, p99.9 or CPU per reply over 1.10× present, or goodput below 0.90×, on any qualified host. Report p99.9 and maximum, not just p99. The client checks every issued frame and drains outstanding replies; completed-in-window, actual-send-in-window and latency-histogram counts describe different cuts, especially with deferred arrivals under quota.

## Matched follow-up: none of the trial arms passes

Run [52852746557](https://github.com/mkusaka/ritsu/actions/runs/52852746557) at `3622d2f6` includes all six arms, five complete rotated rounds per host and two quota cells. Each entry below is the **median of same-round ratios to present Ritsu**, not the ratio of independent medians.

| Arm | One CPU p99, hosts 1 / 2 / 3 | One CPU p99.9, hosts 1 / 2 / 3 | One CPU p99, median of host medians |
| --- | ---: | ---: | ---: |
| Present | 1.00 / 1.00 / 1.00 | 1.00 / 1.00 / 1.00 | 181 µs |
| Tokio | 1.17 / 1.16 / 1.08 | 1.18 / 1.24 / 1.10 | 209 µs |
| Lazy | 4.99 / 4.68 / 4.33 | 5.01 / 5.13 / 4.41 | 838 µs |
| Adaptive | 4.95 / 4.64 / 4.27 | 4.96 / 5.02 / 4.39 | 846 µs |
| Shards | 7.95 / 11.49 / 7.07 | 12.72 / 13.56 / 12.19 | 1,348 µs |
| Yield | 1.68 / 1.64 / 1.56 | 11.40 / 11.81 / 9.95 | 290 µs |

Host 1 qualifies; host 2 has 19.3% reference IQR and host 3 has 12.1% plus a round with 146.9 µs launch lag. Keep those hosts for diagnosis, not passage. Yield shortened p99 on the qualified host from 838 to 288 µs, but increased p99.9 from 977 to 2,236 µs, not the 216 µs qualification ceiling. Shards raised both percentiles. The adaptive patrol barely changed either one. In the half-CPU bandwidth cell all host p99 ratios were at most 0.98 and p99.9 was also within the bound, with 100 observed throttles per 10 s in each sample.

## Trace and interpretation

The shared driver allows one event role. The worker that takes it can wait in `epoll`; a computing worker checks roughly every 50 µs or 64 turns when sources are live, but a failed `take_role` does not serve an event. A 1 ms patrol can help queued work on another worker; it is not a 1 ms event-poll timer. With one CPU, an OS-runnable event waiter may still have no CPU while the other worker executes consecutive computing polls. Alternatively, the event waiter can run but deliver late, or the delivered work can sit in a queue. The activation counts do not discriminate among those cases.

Run `quota-trace` separately, with 2 s windows. It keeps raw TCP readiness (`sock_def_readable`), `sched_wakeup` and `sched_switch`, epoll returns and OS yields, plus server read-waker and first-poll marks and client identities. Correlate the socket's peer port with the completed frame's sequence and use Linux monotonic timestamps; a successful read inside an already-in-flight poll has zero wait to first poll. For each joined request, split ready-to-wake and wake-to-poll into time the eventual waker/poller was runnable off-CPU and the residual. Before the wake, the residual includes event wait and handling, not just time blocked on the atomic role. After the wake it includes notification publication, queue service and any time the eventual poller was not runnable. Keep unmatched-wake time separate. Report the rest of the client latency separately. Average these additive terms over **the same client p99–p99.5 band**, not differences or sums of independent percentiles. Report the named threads' CPU, kernel run slices, read polls, delivered wakes, compute polls and empty wait counts. The kernel trace is diagnostic, not a proof of scheduling or a trace of the archived run.

Require complete trace boundaries, no dropped events, at least 99.5% overall joins and 99% joins in that tail band; reject a split if traced p99 differs by more than 15% from its uninstrumented comparison on the same runner or moves the arm ordering around the gate. The diagnostic records that comparison immediately before each trace. The read-waker adapter and extra counters can perturb placement and latency. Filter TCP readiness by listening port and pair by timestamp/sequence; if partial frames, ambiguous joins or unexpected CPU migrations dominate the cohort, report them instead of assigning a cause. Native Linux/BPF access and a usable kernel image are necessary. Mac replays are not timing evidence.

[Trace run 52852759536](https://github.com/mkusaka/ritsu/actions/runs/52852759536) wrote usable raw files even though the job reports missing boundaries. The parser mistook the trailing blank lines emitted after `end` for a missing marker. The repaired reducer requires one ordered marker pair, checks switch continuity, and excludes requests whose attribution needs an off-CPU interval with no recorded wake. It does not label such intervals runnable or asleep by assumption.

In host 2's recovered `proto-lazy` trace, 39,999 of 40,000 requests joined, including all 200 in the selected p99 band. The band averaged 862.43 µs: **776.80 µs CPU wait before the wake**, **21.54 µs other readiness-to-wake service**, **0.00 µs CPU wait after wake**, **37.86 µs wake-to-poll residual**, and **26.23 µs outside ready-to-first-poll**. Worker 0 spent 1.327 of the two seconds on CPU, 1.320 seconds in computing polls; its p50/p99 continuous kernel slices were 656/937 µs. Worker 1 delivered and polled all 39,999 matched reads. The lookout contributed about 2 ms CPU and no matched read wake. The exact traced p99 was 830.44 µs; the 862.43 µs figure is the band mean, not a percentile. This diagnosis describes the traced sample; the aborted workflow lost its same-runner calibration rows. The fixed harness saves the comparison before reduction.

The other two recovered lazy traces corroborate the split: 780 of 883 µs and 792 of 868 µs were runnable time before wake. The worker indices flipped on host 1. On host 2, adaptive moved little (763 µs runnable before wake in an 866 µs band). Shards split runnable wait across event delivery (425 µs) and the subsequent poll (372 µs) and had an additional 317 µs in the event-service residual. The first yield trace's p99 was about 1,170 µs versus about 290 µs in the uninstrumented screen on the same architecture; it cannot establish the cause of the production-shaped yield tail without an intact calibration.

## Repair trial

`one-cpu-yield` is opt-in and Linux-only. On a shared queue, with at least two workers but a startup parallelism hint of one, it can yield to the OS after a long turn and a missed event look, only if a movable self-woken runnable is in hand. It puts that task back before yielding, without announcing a lone task as spare, and runs the existing patrol first. Event-role rights and the lookout and wake rules do not change. The hint is not a live limit and `sched_yield` does not guarantee which thread runs next.

`python3 -B perf/onecpu_replay.py` checked 3,600 phase/control cases: under the assumption that the ready peer runs on yield, the model's worst wait falls from 899 to 99 model µs; if the peer cannot run the model predicts no gain. This is a counterfactual, not replay of the archived trace. The trial is rejected if a runnable event waiter does not get an earlier slice, the tail stays above the gate, or help/light-load regresses. On one CPU, compare the 5,000/s light cell and both blocked-worker first/series cells with the lazy control; require light CPU/reply and p99 within 5% and blocked help p99 no more than 5% worse (also retain the existing absolute help limits). A workstation build or successful model cannot qualify the feature. In the [one-CPU guards](https://github.com/mkusaka/ritsu/actions/runs/52852772405), the blocked child still started at about 1.08 ms p99 for both first and series stalls; the patrol counters showed no change in attribution. The three light-load hosts all had more than 10% p99 IQR in the lazy reference, so do not read their mixed ratios as a pass. The quota screen rejects the yield experiment regardless; do not adopt it. Consider an existing arm first if it passes all of these checks.

**Next candidate, not implemented:** make the already scheduled worker collect work from every event queue when the configured workers outnumber CPUs. In the shared layout, an idle worker must leave event service to an active worker instead of holding the event role across a park. In the sharded layout the scheduled worker needs to collect from other shards too. The transition must use the existing park/retirement exclusion or an equivalent acknowledgement: a timeout-zero epoll poll must not consume an edge-triggered bell owed to a parked worker. Keep an idle kernel waiter when no worker is active, preserve existing rescue when a worker stops inside user code, and never hold a worker permit across arbitrary polls or wakers. This targets the off-CPU delay without guessing the kernel slice. In a fixed-cost counterfactual that subtracts each raw trace request's runnable-off-CPU time and reranks, lazy p99 remains 276–332 µs and shards remains 1,065–1,176 µs across the three captures. This is not a prediction for a scheduler change: remaining service, queue and client costs are held fixed. It rules out claiming a pass from removing CPU wait alone in those samples. The trial also needs to keep event delivery and subsequent polls together where safe and measure whether the wake-to-poll delay actually falls.

## Cause and a system call that repairs it

**Cause.** The tail is the time until the kernel acts on a wakeup that it has already accepted. The
traces fit lazy preemption: Linux only marks the running thread and switches at its next return to
user space, after a system call or an interrupt, at the latest the 1 ms tick. This is inferred from where
the threads are switched. The preemption model of the kernels was not read. In trace run 52873966956 (ARM64,
three hosts, about 200 requests per host in the p99–p99.5 band):

| Arm | What the slow request waits for | Longest slice in the band, median |
| --- | --- | ---: |
| Present | The connection owner computes and looks at its own queue after each turn. That call lets the other worker run | 123–132 µs |
| Tokio | The computing worker writes to the event descriptor after a turn. That call lets the other worker run | about 208 µs |
| Shared lazy | The computing worker misses the event role and makes no call, so it runs until the tick. The other worker is runnable 4–7 µs after readiness | 873–918 µs |
| Shared `few-cpus` | Both workers are runnable. The one that has detached the event is preempted before it calls the waker, and the other computes until its slice has ended | 2,819–2,835 µs |

In 596 of 603 slow `few-cpus` requests the worker that later called the waker had been preempted while
runnable. The replay in [few CPUs](few-cpus.md) let the running worker take the event at its next
boundary, but the event was already in the hand of the preempted one. So it predicted 326 µs instead
of 2.9 ms.

So 2.9 ms is a kernel time slice, rounded up to the tick. This is supported, not proved. On the hosted runners
with 4 CPUs the usual default is 2.1 ms (computed, not read), and the slices end near 3 ms on a tick. In the
container described below the default is 2.8 ms (read). There the slice was changed for the server alone with
`sched_setattr`. At 1.4 ms `few-cpus` p99 fell from 2,990 to 1,978 µs, at 0.7 ms to 1,929 µs. The
prediction was 1.5 and 0.8–1.0 ms, so it failed: rounding explains the first value but not the second. The
shared control stayed at 969 µs against 973 µs, as predicted for a turn that the tick ends. Kernel stacks of the preemptions agree: at
returns from system calls in the present core and Tokio, at interrupts in the control.

**Ranking test.** A container on Linux 7.2 (ARM64) with the server on one CPU and the client on
another ordered present, Tokio, both controls and shared `few-cpus` as the hosted runs did. The machine
was shared and loaded. Use these numbers to rank ideas, not as a verdict. Rounds of 1 s, only those
with a client launch lag up to 100 µs:

| Arm | Qualified rounds of 12 | p99, median | Against present | p99.9, median |
| --- | ---: | ---: | ---: | ---: |
| Present | 9 | 142 µs | 1.00 | 698 µs |
| Tokio | 9 | 182 µs | 1.28 | 244 µs |
| Shared adaptive control | 8 | 958 µs | 6.76 | 1,073 µs |
| Candidate, shared | 9 | 120 µs | 0.85 | 433 µs |
| Owned queues replaced by the shared one | 8 | 114 µs | 0.81 | 224 µs |

Owned queues themselves were at 1,212–1,495 µs in earlier runs, about 10–12×, with and without the first
design below.

**Designs.** The predictions were written down before the trials.

1. *One system call after a missed event role.* Predicted 1.0–1.1× for the shared queue and no change for
   owned queues. Measured 0.87× and 9.7×. The runnable stays with the computing worker, so the other
   one serves its events and sleeps again. The rejected yield offered the runnable first and gave up
   the slice as well.
2. *No calls for spare workers, except from the lookout.* Predicted 1.0–1.3× for owned queues. Measured
   1.92× together with the first design, and shared p99 beside a blocked worker rose from 3.0 to
   8.6 ms.
3. *Yield at a turn boundary.* Already measured on hosted runners, see the table above. Not repeated.

The candidate has the first design, for the shared queue only. **No design repaired owned queues.** Using the
shared queue instead when workers outnumber CPUs would (last row above), but help beside a
blocked worker is then that of the shared queue: p99 of 3.0 ms instead of 1.06 ms in the container.
That is a separate decision and not part of the candidate.

The condition uses `available_parallelism` at startup. A later change of affinity or quota can cost
the improvement, but no task or event is held back for it, and calls for a second worker beside a
blocked one are unchanged. With enough CPUs the only addition is one test of a flag after a missed role.
`tests/kernel_entry.rs` checks on one and on more CPUs when the call is made.

**Seccomp.** `kernel_entry` was run on one CPU under filters for `getppid` alone. With an error result it passed.
With kill and with trap the process ended with SIGSYS. Only a runtime with more workers than CPUs makes the call.
A Docker profile that refuses it did not start a container here at all, because `runc` itself makes the call
after it has set the filter.

**Hosted verdict for the shared candidate.** Five rounds of 10 s on three hosts for each architecture, judged by
`replacement_judge.py`. The runs are [x64](https://github.com/mkusaka/ritsu/actions/runs/52972981608) and
[ARM64](https://github.com/mkusaka/ritsu/actions/runs/52972986237) at `e784c2f2`, then
[x64](https://github.com/mkusaka/ritsu/actions/runs/52976463380) and
[ARM64](https://github.com/mkusaka/ritsu/actions/runs/52976467262) at `120f422d` with the same runtime code and the third
cell. Ranges are over the hosts, against the present core:

| Cell | Architecture | p99 | p99.9 | Verdict |
| --- | --- | ---: | ---: | --- |
| One CPU | ARM64, both runs | 0.84–0.88 | 0.82–0.87 | pass, pass |
| One CPU | x64, both runs | 0.82–0.88 | 0.68–0.92 | pass, then none: one host had a noisy reference |
| Half a CPU | both, both runs | 0.94–0.97 | 0.93–0.96 | pass |
| Four workers on two CPUs | ARM64 | 0.24–0.28 | 0.74–0.94 | pass |
| Four workers on two CPUs | x64 | 0.13–0.51 | 0.60–2.95 | none: only one of three hosts qualified |

On the two x64 hosts without a verdict the p99 of Tokio, 14–24 µs, varied by more than the 10% that the rule allows.
The candidate was at 0.13 and 0.16 of the present core there. The rule stays as it was set. On two x64 hosts p99.9
was 2.8 and 2.95 times the present core, 625 and 327 µs, and Tokio was at 1.5 and 3.1 times. That metric has no limit
in this cell. The owned layout missed one CPU at 9.4–19.0× and four on two at 3.3–8.5×.

The x64 group was [repeated](https://github.com/mkusaka/ritsu/actions/runs/52999051684) at `120f422d`. One CPU and half a
CPU pass there. Four workers on two CPUs were at 0.15–0.44 for p99 and 0.63–3.25 for p99.9, again without a verdict:
one of three hosts qualified. Both x64 runs together have two qualified hosts of six, always because of the spread of
Tokio at 14–51 µs. The judge treats equal host numbers of two runs as duplicates, so they were renumbered in a copy.
A further repeat is unlikely to qualify every host.

### Why p99.9 is high with four workers on two CPUs

**Cause.** A worker that has events to serve waits, runnable, behind the computing worker for one kernel slice. In a local
trace 132 of 175 slow episodes had such a worker. The mean wait for the CPU was 2.25 ms, and an episode took 3.1 ms at
the median. The other CPU was idle for 38% of that time at the median, but the kernel did not move the
waiting thread there. `getppid` offers a switch, and with one CPU the kernel takes it. Here the waiting worker has often just run, and
the computing one keeps its slice although it enters the kernel every 100 µs. The trace is from the
container on ARM64. That x64 runners have the same cause is likely, not shown.

**Designs.** Predictions were written down before each trial. Medians of 19–24 qualified rounds of 1.5 s on a loaded machine:

| After a missed event role | p99.9, µs | Present in the same rounds, µs | One CPU |
| --- | ---: | ---: | --- |
| `getppid`, as in the candidate | 3,187–3,564 | 460–752 | p99 111–112 µs |
| 1. `sched_yield`, runnable kept in hand | 612–838 | 460–752 | unchanged |
| 2. `getppid`, then `sched_yield` after a second miss | 1,675 | 460 | unchanged |
| 3. Ask the queue with `poll`, which takes no event, and `sched_yield` if events still wait at a second ask | 633 | 752 | unchanged |

The third removes the excess. It has a price beside another process that computes on the same CPUs, because a yield gives
up the rest of the slice. CPU time in ms per second, medians of six rounds:

| Placement | Present | Candidate | Design 1 | Design 3 |
| --- | ---: | ---: | ---: | ---: |
| Two workers on one CPU | 526 | 540 | 474 | 473 |
| Four workers on two CPUs | 555 | 623 | 250 | 272 |

All requests were served, and p99 was not worse than with the candidate (2.5 against 5.2 ms on two CPUs). The loss falls on the
computing task of the program. The prediction was a loss of at most 5%, so the design is not in the candidate.

**Local ranking.** Two workers on two CPUs are unmeasured. Four workers on two CPUs missed 1.10× in the container in 24 rounds of 1 s:

| Arm | Qualified rounds of 24 | p99, median | Against present | p99.9, median |
| --- | ---: | ---: | ---: | ---: |
| Present | 15 | 120 µs | 1.00 | 686 µs |
| Tokio | 17 | 223 µs | 1.86 | 743 µs |
| Shared adaptive control | 18 | 920 µs | 7.69 | 3,990 µs |
| Candidate, shared | 17 | 201 µs | 1.68 | 3,383 µs |

The candidate had 7 rounds at 105–124 µs and the others at 189–4,833 µs. The present
core also had rounds up to 1,216 µs. The hosted hosts do not show this p99. The slices above
fall into the p99 when the machine is loaded. Its limit is in
[row 3](task-core-swap-checks.md) of the replacement checks.

## CPU sizing is separate

- **Present Ritsu** defaults to Rust `available_parallelism()` in [`RuntimeBuilder`](../crates/ritsu/src/runtime/builder.rs); the **prototype** takes an explicit count in `Builder::new(workers)`. Neither the workload nor the trial silently reduces the requested two workers. [Rust 1.101](https://github.com/rust-lang/rust/blob/1.101.0/library/std/src/sys/thread/unix.rs) on Linux combines the calling thread's affinity with recognized cgroup v1/v2 bandwidth limits, rounding down and clamping the quota to at least one. A read failure or changed placement is not a reliable CPU budget.
- **[Tokio 1.55.0](https://docs.rs/tokio/1.55.0/tokio/runtime/struct.Builder.html#method.worker_threads)** uses available parallelism for its multithreaded default; `TOKIO_WORKER_THREADS` and explicit `worker_threads` can override it. The current-thread runtime is separate.
- **[Go 1.25+](https://pkg.go.dev/runtime#GOMAXPROCS)** sizes `GOMAXPROCS` (parallel Go execution, not total OS threads) from logical CPUs, affinity and Linux quota where available. Fractional quota rounds up, with a floor of two unless logical CPU count or affinity is below two. The runtime can refresh the default periodically; explicit limits and compatibility settings can disable that behavior.
- **OpenJDK HotSpot**, using modern container support, takes the smaller of affinity and the rounded-up quota; `-XX:ActiveProcessorCount` overrides its count. Pools use it differently: the [common fork/join pool](https://docs.oracle.com/en/java/javase/21/docs/api/java.base/java/util/concurrent/ForkJoinPool.html) aims at one less than available processors (at least one in ordinary configurations), not a process-wide worker cap. See the [HotSpot implementation](https://github.com/openjdk/jdk/blob/jdk-25%2B36/src/hotspot/os/linux/cgroupSubsystem_linux.cpp).
- **[.NET 6+](https://learn.microsoft.com/dotnet/api/system.environment.processorcount)** reports the minimum of logical processors, affinity and rounded-up CPU limit at runtime startup. `DOTNET_PROCESSOR_COUNT` can override it. The portable [ThreadPool](https://learn.microsoft.com/dotnet/core/runtime-config/threading) uses it for the default minimum worker count, not as a fixed maximum.

Default sizing reduces accidental oversubscription; it does not solve a fixed two-worker deployment, or make a fractional quota's bandwidth available sooner.
