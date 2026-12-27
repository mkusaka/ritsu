# 0012 The worker driver as the default

**Question.** Does one reactor thread wait for all sockets, or each worker for its own?

**Rule.** Limits were [fixed in advance](../defaults.md#limits). One counts as broken if
both hosts exceed it in at least 4 of 5 rounds.

| Commit | Complete runs | Result for the worker driver | Then |
| --- | ---: | --- | --- |
| ffb3bd26 | [1](../defaults.md#limits-applied) | p99 of sockets on a busy worker 7.3 and 5.1 times | Bound in time, 0015 |
| 0475dedf | [1](../defaults.md#second-run-of-the-worker-driver) | All met. Timer p99 1.45 times on one host | Default kept, because of the next run |
| 58911b1a | [1](../defaults-replay.md) | Timer p99 without connections 1.28 and 1.19 times | Skip looks without sockets |
| 7775e2d8 | [2](../defaults.md#two-runs-after-skipping-unneeded-looks) | One run broke timer p99 with 5,000 idle connections | 0017 |
| 74fd1ed3 | [2](../defaults.md#two-runs-with-timers-owned-by-the-worker) | One spawn cell broke in each run, never the same | 0016 |
| 8206fc20 | [2](../defaults.md#two-runs-with-plain-sleeps-for-workers-without-sockets) | No limit broke | Default changed |

**Gain.** With 1,000 busy connections: replies per second +10 to +44%, p99 -68 to -30%,
p50 -3 to +29%, see [defaults](../defaults.md).

**Decision.** The worker driver is the default of a `Runtime` on Linux and macOS since
[3dcd57f8](https://github.com/mkusaka/ritsu/commit/3dcd57f8). The owner chose it.
`IoDriver::ReactorThread` goes back.

**Why.** The event no longer needs a second thread. Earlier
[placement tests](../io.md#linux-placement-decision) with Tokio showed that moving only
the readiness to another thread costs 13.61 µs for each round trip.

**The slower median.** Stated afterwards, 2026-12-27. The limits were fixed before the runs
and had none for the median under saturation. The owner had agreed to change the default
once every limit held in two runs. The slower median was found and published with the
change. It was judged acceptable against the gain in replies and p99.

**Not covered.** More than two workers, physical networks, and macOS with this rule.
The judge script still prints that the candidate fails, because its gain rule also counts
spawn cells. The page explains why they belong to the other question.

**What would change it.** The prototype, see 0010.
