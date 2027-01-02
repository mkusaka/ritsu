# ARM64 busy-worker: measure the wait before changing the scheduler

The ARM64 p99 gap is real in the archived burst workload. Its cause is **not yet established**. Keep the original row and add `busy-worker-paced` to compare the same 64 connections, 64-byte frames, 5,000 replies/s and one 100 µs computing task without millisecond timer bunching. This second row tests a different arrival process; it does not supersede the first result or justify a scheduler change by itself.

## Trace runs: not calibrated, no cause

Runs [52876857779](https://github.com/mkusaka/ritsu/actions/runs/52876857779) (ARM64) and [52876870575](https://github.com/mkusaka/ritsu/actions/runs/52876870575) (x64) at `ad6e3a7e`, three hosts each. All six jobs are red because the harness exits with 1 when any row misses its calibration. Nothing crashed, and the raw files are complete.

| | ARM64 | x64 |
| --- | ---: | ---: |
| Rows reduced, of 81 | 79 | 81 |
| Rows qualified | 20 | 21 |
| Of them in `busy-worker-no-idle` | 12 | 14 |
| Hosts where `busy-worker` qualifies for both lazy and Tokio | 0 of 3 | 0 of 3 |
| Traced minus untraced p99 without `no-idle`, median (quartiles), µs | 22 (15–30) | 39 (14–64) |
| Fewest joined requests in a reduced row | 99.98% | 99.97% |

Two ARM64 rows of `proto-lazy-slot` on host 1 were not reduced, as 50 of 51 requests in the tail band joined and the rule asks for 99%. Most of the others miss because tracing adds tens of µs to an untraced p99 that is itself often only 20–125 µs, beyond the 15% allowed. Some also change the share of close arrivals by more than 10 points. **By the rule above no request path may be attributed to the lazy–Tokio gap from these runs.** Lazy does not qualify in `busy-worker` on any host.

Two observations from the untraced sample beside each trace, one 2 s round per host and so not a screen:

- The gap itself was not there. On ARM64 (Neoverse-V3 and twice N2) lazy's burst p99 was 36, 80 and 73 µs and Tokio's 35, 65 and 73 µs. The archive's 117–162 µs came from Neoverse-N1. A cause worth 75 µs cannot be looked for on these hosts.
- `busy-worker-no-idle` raises the p99 of every arm to 0.9–1.07 ms, traced or not. Its rows mostly qualify only because the tracing cost is small against that. The spinner changes the workload, so this control cannot say whether guest idle matters.

Next: run the uninstrumented five-round screen below first. Repeat the trace only if the gap reappears there, and with less tracing per request.

## What the archives do and do not show

[ARM64 52845447895](https://github.com/mkusaka/ritsu/actions/runs/52845447895) tested `774c1042` on Neoverse-N1 (no SMT); [x64 52834267252](https://github.com/mkusaka/ritsu/actions/runs/52834267252) tested `ac157c97` on EPYC 7763 (the server's two logical CPUs were SMT siblings). Both used stable 1.101.0, isolated server and client CPU sets, three hosts and eight rounds per host. Values below are ranges across the three host medians, except ratios, which are ranges across host medians of **paired** ratios to present Ritsu. The arms and revisions differ across architectures, so this is not a processor-only experiment.

| Busy-worker metric | ARM64 | x64 |
| --- | ---: | ---: |
| Present p99 / p99.9, µs | 295–315 / 571–850 | 115–122 / 164–213 |
| Tokio p99 / p99.9, µs | 156–211 / 337–594 | 63–94 / 243–494 |
| Lazy p99 / p99.9, µs | 298–328 / 673–1,432 | 61–95 / 191–395 |
| Shards p99 / p99.9, µs | 283–300 / 774–1,039 | Not in this run |
| Tokio / present p99 | 0.53–0.67× | 0.54–0.81× |
| Lazy / present p99 | 0.98–1.09× | 0.53–0.79× |
| Adaptive / present p99 | 1.01–1.11× | 0.57–0.86× |
| Shards / present p99 | 0.98–1.04× | Not in this run |
| Present owner 0 (compute) / owner 1 p99, µs | 265–286 / 310–333 | 120–137 / 47–67 |
| Present / Tokio / lazy server CPU per reply, µs | 219 / 226–228 / 229–230 | 207–211 / 217–226 / 211–218 |
| Client aggregate CPUs, all arms | 0.20–0.22 | 0.06–0.11 |
| Sends within 25 µs of previous send, all arms | 0.21–0.43 | 0.63–0.69 |

Goodput was about 5,000/s on all hosts. Lazy's same-host p99 was 117–162 µs higher than Tokio's on ARM64 and within 7 µs of Tokio's on x64. Owner 1 being slower than the computing owner on ARM64 refutes an explanation based only on connections permanently assigned to the computing owner in present Ritsu. It does not tell us when a movable task got its poll. Unlike on x64, under ARM64's original `even-paced` row Tokio was not consistently faster than lazy. Under `single-5000-64` without compute, the ARM64 Tokio/lazy host medians were 80–85/94–103 µs, not 100–150 µs apart.

The archived child-help probes are **blocking** controls, not measurements of the computing task. Lazy first/series help p99 was 1.08–1.09/1.09 ms on ARM64 and 1.06/1.05 ms on x64, all attributed to the patrol. Adaptive and shards attributed all child starts to a call, but ARM64 first/series p99 was 11.15–11.19/2.34–2.44 ms; x64 adaptive was 11.07–11.13/2.15–2.16 ms. Sharding didn't close the compute gap despite changing help and event delivery.

The archived `counts` job in **both** runs was pinned by the workflow to **x64**, not to the measurement runner selected in the dispatch. For lazy it recorded 0.0036 calls for help and 0 relieved per reply in both jobs, 0.563–0.646 worker sleeps, 1.892–1.914 misses taking the event role, and 3.678–3.777 system calls per reply. The later job's shards arm recorded 0.184 calls for help, 0 relieved, 0.542 sleeps, no role misses and 5.754 system calls per reply. These are separately instrumented x64 counts, not evidence of the ARM64 timing mechanism. The extracted historical `any.csv` rows do not contain compute-wall or on-CPU durations, scheduler activations, busiest-worker CPU or launch lag for the burst client. Neither total server CPU nor average client CPU can substitute for those.

## What would distinguish the causes

The procfs snapshots and BPF probe cover the server's **two original CPUs**, not both workers on a single CPU. Record readiness, epoll and futex returns, named thread running/runnable intervals, read-waker notification, first read poll and compute entry/exit, joined to the client's unique frame. Pair poll slices across CPU migrations, never across a missing switch. The p99–p99.5 cohort is selected by client latency first; average its additive stages, not differences between independent percentiles. `outside_ready_to_poll` excludes the burst client's counted launch delay. It is split into exchange start to TCP readiness, first poll to full frame read, and full frame read to client completion. The last part includes server reply work and client/kernel delivery; it is not a pure client delay. An epoll/futex return near a request isn't by itself a causal match. Compute overlap and the epoll subcohort are diagnostic, not additional additive bins. Guest idle time is not a measurement of the host's physical sleep state.

| Candidate | Control / refutation criterion |
| --- | --- |
| Compute poll exceeds the 100 µs contract | Trace compute wall **and on-CPU** p99; distinguish preemption from calculation. The legacy 50 µs control should move the gap with the measured change in the relevant same-thread overlap if this is the dominant cause. Normal on-CPU durations and no gap movement rule out miscalibration by the required magnitude. |
| Slow cross-core epoll/futex wake | Bound readiness-to-wake and wake-to-poll for the joined cohort, inspect their epoll/futex returns, and compare same-TID vs remote read delivery (plus owner 0/1 in present Ritsu). If the excess is outside the measured wake-to-run window, don't label it CPU wake-up latency without additional evidence; if the entire handoff interval is small, it cannot explain the gap. |
| Guest CPU idle | Compare the original row to the same burst load with an idle-scheduler spinner on each server CPU. Require the trace to show the guest idle intervals actually disappear. An unchanged gap with the same arrivals and compute exposures refutes guest idle as dominant, not invisible hypervisor delays. |
| Client shares a server core or launches late | Verify allowed CPU sets and topology; on ARM64 Linux the client is on separate physical cores as seen by the guest. Re-run with the pinned single pacer, check `near`, launch p99 and client CPU, and compare the burst trace's accounted launch share. An unchanged gap under disjoint placement and qualified smooth arrivals refutes client placement/bunching as dominant. |
| Events only inspected between long polls | Check readiness-to-epoll-return against the computing spans and whether the other thread was runnable. If it accounts for the excess and scales with the cut from 100 to 50 µs, inspect event-role ownership; refute it when the excess is after the read notification or when readiness and handoff fit inside a small fraction of the excess. |
| Own work takes precedence over ready socket work | Look for read notifications followed by a new computing poll on the eventual poller before the read poll. Compare existing `proto-lazy-slot` with `proto-lazy`, and the shard runtime with shared queues (also different lookout hold, so not a pure queue comparison). If excess is before notification or the notified task usually runs before the next compute poll, this order isn't the cause. |
| Tokio's 61-tick I/O check or LIFO slot | Compare Tokio 61 ticks with 1 tick, then 61 with LIFO disabled; all three use the same diagnostic build (`--cfg tokio_unstable`) and otherwise identical settings. Require comparable untraced distributions with default Tokio before using the controls. Either mechanism is refuted as dominant if its isolated change does not remove the advantage and does not move its predicted stage. |

A diagnosis requires that **one measured stage explain most of the deficit on each qualified ARM64 host**, and its control move that stage and the total in the predicted direction. As a minimum for attributing the historical size, require a stage excess of at least 75 µs and at least 2/3 of the paired tail-band difference; the alternative controls must not independently explain that much. If no stage meets the criteria, or multiple changes affect the same stage, leave the cause open. Never use the separate one-CPU result as evidence for this two-CPU workload.

## Free-runner dispatch

Use an immutable integrated ref. `checks=false` is allowed only at a revision whose workflow checks already passed. Start with a one-host ARM64 diagnostic if kernel tracing needs validation, then require three hosts for attribution. `busy-trace` retains a same-host untraced sample per arm/cell, and fails its qualification on sender rate outside 4,950–5,050/s, traced p99 outside 0.85–1.15× untraced, a shift in close arrivals over 10 percentage points, or in the paced cell launch p99 over 100 µs or more than 1% close arrivals. The request reducer requires at least 99.5% overall joins and 99% joins in the tail band. Retain raw files on failure; do not attribute a tail from a failed sample, from arm rankings reversed by instrumentation, or from a missing kernel trace. With four CPUs, the tracer shares a client CPU in the legacy burst case, not in the paced case; this is one reason to require same-host calibration.

```bash
: "${REF:?set the immutable published ref}"
arms=ritsu,tokio,proto-lazy,proto-lazy-slot,proto-lazy-adaptive,proto-lazy-shards
for runner in github-arm64 ubuntu-24.04; do
  gh workflow run prototype.yml --ref "$REF" -f runner="$runner" \
    -f workers=2 -f hosts='[1,2,3]' -f checks=false -f runtimes="$arms" \
    -f groups='["busy-trace"]' -f rounds=1 -f window=2000
  gh workflow run prototype.yml --ref "$REF" -f runner="$runner" \
    -f workers=2 -f hosts='[1,2,3]' -f checks=false -f runtimes="$arms" \
    -f groups='["any"]' -f rounds=5 -f window=10000 \
    -f only='^(busy-worker(-paced)?|even-paced|single-5000-64|closed-64-64|blocked-worker(-first|-series)?)$'
done
```

Read the uninstrumented screen first. Compare same-round ratios by host and require five complete rounds, reference p99 interquartile spread at most 10%, and no change in correctness or effective rate. For the paced row require valid launch and arrival shape on every arm. If a runtime repair follows, keep the original arm in the screen: reject any qualified host with over 5% regression in guard p99 or server CPU per reply, over 10% in p99.9, or over 5% in first/series help p99 versus that arm; existing absolute limits still apply. If the change is to the scenario, keep reporting both workloads as separate results and use the paced cell specifically for a 5,000/s evenly spaced comparison. No runtime repair or gate change is made by adding this screen.
