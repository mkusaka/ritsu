# Keep one worker active while it keeps up

- Board ID: `active-workers`; latest stage: running.
- Rounds: 1; latest result: not recorded.
- Next: one free ARM64 screen of the prototype below.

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
