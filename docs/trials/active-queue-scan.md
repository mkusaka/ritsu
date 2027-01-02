# Collect all live queues from a separate Linux park set

- Board ID: `active-queue-scan`; latest stage: Rejected.
- Rounds: 1; latest result: 22.6× worst shared one-CPU p99.
- Next: Do not keep detached work private across preemption.

## Round 1, 2026-12-31

**Plan:** Collect all live queues from a separate Linux park set; Run paired one-CPU workloads; reject p99 above 1.10× present.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/bb3eb7ec42e76726f174eb4b208139f98743cb26575b10d5d10a76ea2037acb9/docs/few-cpus.md#screen-result); see the report for the matched control, hosts, revision and toolchain.

**Check:** 22.6× worst shared one-CPU p99.

**Act:** Rejected; Do not keep detached work private across preemption.

Archived branch evidence: `origin/perf/more-workers-than-cpus` at [`bb3eb7ec`](https://github.com/mkusaka/ritsu/commit/bb3eb7ec42e76726f174eb4b208139f98743cb26575b10d5d10a76ea2037acb9).
