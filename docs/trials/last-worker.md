# Prefer the last worker without pinning

- Board ID: `last-worker`; latest stage: Parked · not rebuilt.
- Rounds: 2; latest result: 1.153× present ARM64 CPU.
- Next: Decision 0680 leaves A and A+B unbuilt; reopen only with a materially different safe handoff. The separate [queue-visit cuts](queue-visits.md) also missed CPU.

## Round 2, 2027-01-02

**Plan:** Keep the last-worker preference but offer all remaining local work; pair against the present core at its existing CPU/help limits.

**Do:** [Six-host screen](../task-core-sticky.md#fewer-moves-almost-the-same-cpu).

**Check:** Worker changes 0.569→0.116 per reply, held p99 under 2 ms, CPU still 1.153× present.

**Act:** [Decision 0486](../decisions.md#decisions) rejects this as a CPU repair; a real improvement must remove more than migrations.

## Round 1, 2027-01-02

**Plan:** Return wakes to the prior worker and omit the surrounding singleton offer; test forwarding callbacks that may block.

**Do:** [Blocking-waker replay](../task-core-sticky.md#reject-the-split-without-a-local-offer); base/host/compiler not recorded in the decision.

**Check:** Four of six blocking-waker jobs failed.

**Act:** [Decision 0485](../decisions.md#decisions) rejects hidden work; publish both singletons before another callback.

Archived branch evidence: `origin/exp/tokio-burst-gap` at [`0aa45dda`](https://github.com/mkusaka/ritsu/commit/0aa45dda5d7f72034251324bd102b4dc51e4927b89697256f4e6e092716bf139).
