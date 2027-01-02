# Take one task from a shallow queue during search

- Board ID: `shallow-single-steal`; latest stage: Rejected.
- Rounds: 1; latest result: 1.082× Tokio ARM64 CPU.
- Next: Keep the one-task cut only if queue visits and CPU both fall.

## Round 1, 2027-01-02

**Plan:** Take one task from a shallow queue during search; Count task moves and reject CPU >1.03× either runner.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/0b61fab580cf8bc98ca4af9a89df528d326ac9c4e3336ae82ac934870cb20110/docs/task-core-arm-burst.md#one-task-pilot-and-recommendation); see the report for the matched control, hosts, revision and toolchain.

**Check:** 1.082× Tokio ARM64 CPU.

**Act:** Rejected; Keep the one-task cut only if queue visits and CPU both fall.

Archived branch evidence: `origin/exp/arm-burst-cpu` at [`0b61fab5`](https://github.com/mkusaka/ritsu/commit/0b61fab580cf8bc98ca4af9a89df528d326ac9c4e3336ae82ac934870cb20110).
