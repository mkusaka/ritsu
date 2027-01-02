# A busy worker in the prototype evens out its queue with a longer one

- Board ID: `steal-batch-cap`; latest stage: Adopted.
- Rounds: 2; latest result: up to −6% p99 with cap 32.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-28

**Plan:** A busy worker in the prototype evens out its queue with a longer one; Replay the linked control; original cutoff not recorded.

**Do:** [third round](../task-core-prototype.md#results-of-the-third-round); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** With a limit of 32, p99 with 1,000 connections is 4 and 6% lower than without it, on eight hosts.

**Act:** [Decision 0107](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-28

**Plan:** A thief in the prototype takes half of a queue without a limit; use the workload and limit in the linked record.

**Do:** [third round](../task-core-prototype.md#results-of-the-third-round); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** With even queues p99 with 1,000 connections is 1.5% lower with 64 bytes and 4.3% higher with 16 KiB than with a limit of 32, so neither the rule for a win nor that for no difference is met.

**Act:** [Decision 0104](../decisions.md#decisions) closes this approach; later evidence: see the next round.
