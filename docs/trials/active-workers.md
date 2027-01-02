# Keep one worker active while it keeps up

- Board ID: `active-workers`; latest stage: refuted.
- Rounds: 1; latest result: CPU 0.70 / 0.75 of moving on bursts; echo p99 at 1,000
  connections 1.059 of moving, over the 1.05 limit.
- Next: none planned; no second variant, no paid hosts.

## Round 1, 2027-01-03

### Plan

**Hypothesis.** One worker for everything used 0.683 / 0.696 of moving CPU at
64 / 1,000 connections with echo p99 1.027 / 1.025 times moving
([round four](../tokio-burst-gap.md#round-four-where-the-cpu-goes)). Keep every
task in the shared, stealable queues, but do not call a sleeping worker on a
push while the pushing worker keeps up. Then small load should cost about what
one worker costs and still have rescue and capacity.

**Rule.** A worker is *joined* when it has not found its queue empty for
P = 500 µs, or holds more than 32 runnables, and for 100 ms after either was
last true. A push by a worker that is not joined sets the offer bit as now but
skips the call, and only while the lookout is in a published timed wait. Every
other call, the pre-sleep look at offers, stealing and patrol are unchanged.
The lookout keeps its 1 / 10 ms cadence.

**Differences.**

| Earlier design | Difference here |
| --- | --- |
| [Rule 1](../task-core-balance.md#run-2-the-result), the role stays | It chose who waits for events. This chooses when a sleeper is called; the event role is unchanged. |
| [Rule 4](../task-core-balance.md#proposed-design), fewer event looks | Event looks are unchanged. |
| [Rule 2](../task-core-balance.md#proposed-design), late call (never built) | This is that rule, with the clock on the worker's last empty queue, a dwell, and the lookout as observer. |
| [Call only for two or more waiting](../task-core-prototype.md#the-look-before-a-sleep) | Same loss of immediate help: p99 beside a blocked worker went from 0.8 to 7.1–7.4 ms. Here a joined worker calls at once, and the lookout confirms a stuck turn. |
| [0485](../task-core-sticky.md#reject-the-split-without-a-local-offer) | It hid a task from peers. Nothing is hidden here. |
| [0486](../task-core-sticky.md#fewer-moves-almost-the-same-cpu) | It preferred the previous worker and still called. There is no preference here. |
| [Delayed rescue](delayed-rescue.md) | No private queue, placement or new core. |
| [Spin](../decisions/0019-spin-before-park.md) | Nothing polls longer; a worker sleeps sooner. |

**Base and controls.** Patch on moving base `853ea328` (shared layout,
`proto-candidate`), present Ritsu, Tokio 1.55.0, one free GitHub ARM64 host,
Rust 1.101.0, ten paired rounds: bursts at 5,000/s on 64 and 1,000
connections, single requests at 5,000/s, and one closed-loop high-load cell.
Refuted by CPU above 1.03 of present or Tokio, echo p99 above 1.05 of moving,
held p99 above 3 ms, over 2.7 calls per 1 ms sleep, or throughput below 0.98 of
moving.

**Added before the screen, before any run: the stall cell.** The held probe
never suppresses a call, so a separate probe does. A light server on two
workers (one task sleeping 1 ms in a loop) runs a turn that spawns a child and
then blocks 50 ms. *Isolated*: 100 stalls, each after 1.1 s without one, which
is more than 100 quiet looks. *Series*: 25 runs of one seed stall and eight
measured stalls 0–6 ms apart. Report p50, p99 and maximum for present, Tokio,
moving and the trial. Isolated stalls decide nothing: about 10 ms plus a look
is approved for the first stall after quiet. A trial series stall over 3 ms
refutes.

**Lost-wake invariant.** A queued task is published with its offer bit. Its
owner is awake and reaches it unless the current turn does not end. A suppressed
call is safe because the lookout then observes the turn:

- A push publishes the offer, fences, and reads the lookout's "in a timed wait"
  flag. If it is clear, the push calls as now.
- The lookout clears the flag, fences, and calls for any published offer before
  it runs a waker. So a lookout blocked in a callback strands nothing that a
  push suppressed. One of the two sees the other.
- A look at an unchanged turn with queued work, while a peer sleeps, calls the
  peer. A busy peer patrols as now.

This assumes that the OS runs the lookout. It does not repair the
[audited timer attendance case](https://github.com/mkusaka/ritsu/blob/b911b6e1af0623c03e56f0a6d2cafe755bab6d105298651fce82a6c5a58f0ea2/docs/audit-candidate-3.md#high-a-timer-that-nobody-attends).
The existing proof obliges an offer to be followed by a call; the patch drops
that obligation, so the proof does not cover it.

**Breaking schedule.** The lookout clears its flag, sees no offer and blocks in
a waker. A push that read the old flag suppresses its call, and its turn then
blocks on the pushed task. Without the fence pair the task is lost. The planted
fault skips the recheck after the flag read.

**Is the observer free?** The thread and its partial-sleep look exist in
`853ea328` and are part of the moving control's cost. Its cadence is not 3 ms
by itself: after 100 looks without a find it looks every 10 ms, and a stall is
then helped after up to about 11 ms (one slow interval and one fast confirmation). That is the
[approved first stall after quiet](../adaptive-lookout.md#service-contract),
but today a push usually calls a sleeper at once, so isolated stalls in a
running but light server would now wait for the clock.

**Prediction.**

| Limit | Prediction | Basis |
| --- | --- | --- |
| CPU ≤1.03× present and Tokio, bursts | pass | One worker was .74–.81× present and .69–.78× Tokio by host; the moving control already pays the lookout. |
| Burst p99 ≤1.05× moving | pass at the median, risky on one host | Paired one-worker / moving by host at 64: 1.026, 1.008, 1.060, 1.072, 1.017; at 1,000: 1.005, .982, 1.072, 1.064, 1.025. Two of five hosts miss at each depth. |
| Single p99 and CPU at 5,000/s | pass, weakly | One worker is not recorded for singles. |
| Held p99 ≤3 ms, `probe help` | pass, about 2 ms on two CPUs and one CPU, under 2 ms at half quota | See below. |
| Calls per 1 ms sleep ≤2.7 | pass, as moving | A lone runnable is run by its owner; cadence is unchanged. |
| Idle calls | zero | The lookout rests when all workers sleep. |
| Throughput ≥0.98× moving | pass at saturation, unknown between | A saturated worker never finds its queue empty, so it stays joined. |

The held probe has a task that computes and yields. If it and the blocker are
on different workers, the peer is awake and its patrol takes the child, as now.
If both are on one worker, that queue is never empty, so it is joined and the
push calls at once, as now. So the probe does not exercise a suppressed call.
An isolated stall in a light server does, and gets the 10 ms case above.

**Join and dwell.** The one-worker traces had p99.9 busy episodes of 124 / 136
µs and at most .003 per 1,000 replies over 500 µs; the deepest episode sent 15
replies. So bursts should not join. The condition is "never empty", not depth
between bursts, so a dwell longer than the gap does not hold the second worker:
the next burst does not renew it. At high load, a 100 ms dwell bounds
join changes to about ten a second. These traces are not recorded at high load.

### Do

Prototype [patch](../../perf/active-workers.patch) with a
[Shuttle model](../../perf/active_shuttle.rs): 100,000 random schedules pass and
the planted early flag read fails (the plan worded the fault as a skipped
recheck). Blocking-waker, runtime, shutdown and lookout
integration tests pass on the patched tree. Two lookout unit tests fail on the
unpatched base as well as with the patch (local macOS), so they screen nothing
here. The
[collector](../../perf/active_workers.py) applies the
[stall probe](../../perf/active-stall.patch) and then the patch to `853ea328`.

One run, [53354257250](https://github.com/mkusaka/ritsu/actions/runs/53354257250),
at `b3c136e6`: one Neoverse-V3 host, Rust 1.101.0, ten paired rounds, no invalid
window. One variant; no paid host.

### Check

Ratios are medians of ten paired rounds; CPU is cgroup time per reply.

| Cell and unit | Control | Trial | Duplicate spread | Verdict |
| --- | --- | --- | --- | --- |
| Burst 64, CPU µs/reply | present 5.94, Tokio 6.48, moving 6.89 | 4.78 (0.80 / 0.74 / 0.70×) | none run; by round 0.68–0.72× moving | pass |
| Burst 1,000, CPU µs/reply | present 7.06, Tokio 7.41, moving 7.79 | 5.82 (0.83 / 0.78 / 0.75×) | 0.73–0.80× | pass |
| Burst 64, p99 µs | moving 20.8 | 21.4 (1.022×) | 3 of 10 rounds over 1.05× | pass |
| Burst 1,000, p99 µs | moving 24.9 | 26.4 (1.059×) | 5 of 10 rounds over 1.05× | **refuted** |
| Single 5,000/s, CPU and p99 | moving 6.98, 18.0 | 6.97, 17.9 | CPU 0.99–1.05× | pass |
| Closed 1,000 × 64 B, CPU µs/reply | present 4.62, Tokio 4.36, moving 4.50 | 4.54 (0.98 / 1.040 / 1.010×) | 1.03–1.05× Tokio | **over** against Tokio; moving is 1.032× Tokio |
| Closed, replies/s | moving 443,832 | 440,452 (0.990×) | — | pass |
| Held p99 ms: two CPUs / one / half quota | moving 2.00 / 1.99 / 1.91 | 1.97 / 1.99 / 1.81 | — | pass |
| Calls per 1 ms sleep | moving 2.10 | 2.10 | three runs | pass |
| Series stall, p99 / max µs, 200 | present 100,141 / 100,755; Tokio 51,187 / 52,992; moving 18 / 95 | 21 / 113 | — | under 3 ms; suppression not shown |

Stall cell p50 / p99 / max in µs: isolated present 25,072 / 50,232 / 50,367,
Tokio 50,060 / 50,072 / 50,109, moving 9 / 20 / 100, trial 10 / 103 / 112;
series present 25,085 / 100,141 / 100,755, Tokio 50,058 / 51,187 / 52,992,
moving 6 / 18 / 95, trial 6 / 21 / 113.

Idle calls and join changes were not measured, so oscillation at high load is
unknown. Trial burst p99 at 1,000 stayed below present
(28.5) and Tokio (27.6), but the limit set before the run is against moving.

### Act

Refuted; not adopted. Leaving the second worker asleep does give the one-worker
CPU saving, and voluntary switches per reply fell from 0.42 to 0.22. At 1,000
connections it costs p99. Closed-loop CPU also misses the limit against Tokio,
1.040× and over 1.03 in every round; the moving control itself is at 1.032×.

The prediction of about 10 ms for an isolated stall was wrong: the trial waited
10 µs at the median. The stall cell therefore does not show that any of its
pushes had the call suppressed. It is no evidence for rescue after a suppressed
call. The patch leaves the flag clear while the lookout rests, and a light server
may rest between its sleeps, which would make each push call at once; this was
not traced. The source of the p99 cost was not
traced either.
