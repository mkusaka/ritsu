# Yield on an event-role miss above CPU count

- Board ID: `oversubscribed-yield`; latest stage: Rejected.
- Rounds: 1; latest result: 2,236 µs p99.9 on ARM64.
- Next: Revisit only if both tails pass.

## Round 1, 2026-12-31

**Plan:** Yield on an event-role miss above CPU count; Replay one-CPU tail; reject either percentile above the present-core limit.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/bb3eb7ec42e76726f174eb4b208139f98743cb26575b10d5d10a76ea2037acb9/docs/one-cpu-tail.md#repair-trial); see the report for the matched control, hosts, revision and toolchain.

**Check:** 2,236 µs p99.9 on ARM64.

**Act:** Rejected; Revisit only if both tails pass.

Archived branch evidence: `origin/perf/more-workers-than-cpus` at [`bb3eb7ec`](https://github.com/mkusaka/ritsu/commit/bb3eb7ec42e76726f174eb4b208139f98743cb26575b10d5d10a76ea2037acb9).
