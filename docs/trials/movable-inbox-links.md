# Keep links to the jobs that can move in the inbox

- Board ID: `movable-inbox-links`; latest stage: Adopted.
- Rounds: 2; latest result: 506 µs scan vs 227 µs deque.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-26

**Plan:** Keep links to the jobs that can move in the inbox; Replay the linked control; original cutoff not recorded.

**Do:** [measurement](../storage.md#storage-and-admission-comparisons); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The newest one is found and removed in constant time.

**Act:** [Decision 0030](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-26

**Plan:** Search the inbox for a job that can move; use the workload and limit in the linked record.

**Do:** [measurement](../storage.md#storage-and-admission-comparisons); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** With one such job in four the scan took 506 µs against 227 for VecDeque.

**Act:** [Decision 0029](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.
