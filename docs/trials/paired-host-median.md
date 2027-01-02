# Judge individual control pairs, then combine hosts

- Board ID: `paired-host-median`; latest stage: Adopted.
- Rounds: 1; latest result: 20.0 µs/reply at the slow end of the Tokio x86-64 hosts.
- Next: Apply limits per cell, not to pooled replies.

## Round 1, 2027-01-02

**Plan:** Judge individual control pairs, then combine hosts; Reject a vote not paired within its own host and configuration.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/0b61fab580cf8bc98ca4af9a89df528d326ac9c4e3336ae82ac934870cb20110/docs/task-core-swap-checks.md#rule-of-the-free-runners); see the report for the matched control, hosts, revision and toolchain.

**Check:** 20.0 µs/reply at the slow end of the Tokio x86-64 hosts.

**Act:** Adopted; Apply limits per cell, not to pooled replies.

Archived branch evidence: `origin/exp/arm-burst-cpu` at [`0b61fab5`](https://github.com/mkusaka/ritsu/commit/0b61fab580cf8bc98ca4af9a89df528d326ac9c4e3336ae82ac934870cb20110).
