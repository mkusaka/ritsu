# Adjust lookout cadence without losing held help

- Board ID: `adaptive-lookout-history`; latest stage: Parked.
- Rounds: 6; latest result: not recorded for the opt-in guard; the last branch comparison was a projection.
- Next: Repeat the last opt-in repair on matched hosts before changing defaults.

## Round 6, 2026-12-31

**Plan:** Compare an independent 150 µs confirmation with a funded 750 + 150 µs schedule; require series child-start p99 ≤1.5 ms and idle silence.

**Do:** [Projection and screen](https://github.com/mkusaka/ritsu/blob/74858c5289f730a0c6eb01abe5efdcf32101c9f5c4e3ba1212fecdb3c35687cc/docs/lookout-confirmation.md#alternatives-and-cost).

**Check:** 150 µs confirmation alone projected up to 1.59 ms p99; the funded arm projected 1.05–1.34 ms. Hosted timing not recorded.

**Act:** Park the opt-in candidate pending the same-host held-help and cost screen.

## Round 5, 2026-12-31

**Plan:** In the opt-in adaptive clock, require a slow look before a retry buys a fast tick, and 9 ms of elapsed rest before a cold rearm can be fast; Reject held p99 above the documented help bound.

**Do:** [Budget proof and counterexamples](../lookout-budget.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** With hold 1, a find followed by a retry on the last held tick could repeat two 1 ms looks per find, and a short rest independently gave away a fast baseline.

**Act:** [Decision 0391](../decisions.md#decisions) records this round as adopted; Repeat the last opt-in repair on matched hosts before changing defaults.

## Round 4, 2026-12-31

**Plan:** Compare fixed holds of 8, 16 and 100 quiet looks, age through rest, and reserve refreshes for confirmed finds; use the workload and limit in the linked record.

**Do:** [Criteria and replay](../lookout-hold.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The lasting-child replay reached 2 ms p99 for 9–30 ms gaps only with 100 looks, which also raised the rare-find model from 108.1 to 190.9 looks/s; test that cost without an idle timer or an unbounded fast retry streak.

**Act:** [Decision 0390](../decisions.md#decisions) records this round as parked; later evidence: see the next round.

## Round 3, 2026-12-31

**Plan:** Try one adaptive clock in place of sleeping workers' default patrols (also answers the watch trial's branch-local 0326); use the workload and limit in the linked record.

**Do:** [Adaptive lookout](../adaptive-lookout.md), [schedules](../lookout-schedules.md), [hold trial](../lookout-hold.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Eight 1 ms quiet looks cover the original series but 444 of 665 stalls at 15 ms periods reached the slow clock in replay, so the gap to cover and the three-host verdict remain open.

**Act:** [Decision 0389](../decisions.md#decisions) records this round as parked; later evidence: see the next round.

## Round 2, 2026-12-30

**Plan:** Let the 10 ms lookout replace 1 ms patrols by sleeping workers; use the workload and limit in the linked record.

**Do:** [Three-host screen](../research-light-load.md#one-lookout-clock-for-sleeping-workers); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** CPU/reply fell 29–31% on x64 at 5k singles, but blocked-worker p99 rose 62.65× on x64 and 13.74× on ARM64 against a 2× limit, so try adaptive sampling without changing the default.

**Act:** [Decision 0342](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.

## Round 1, 2026-12-28

**Plan:** One sleeper in the prototype watches the others until it finds work; use the workload and limit in the linked record.

**Do:** [third round](../task-core-prototype.md#results-of-the-third-round); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The look each millisecond costs 1.1 us or 7% for each reply at 5,000 requests/s and explains the distance to the present core. It is the price of helping within a millisecond.

**Act:** [Decision 0106](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.

Archived branch evidence: `origin/perf/earlier-confirmation` at [`74858c52`](https://github.com/mkusaka/ritsu/commit/74858c5289f730a0c6eb01abe5efdcf32101c9f5c4e3ba1212fecdb3c35687cc).
