# Longer probes, or none while older waiters exist

- Board ID: `channel-probe-length`; latest stage: Rejected.
- Rounds: 2; latest result: not recorded.
- Next: Repeat only with a change that addresses the recorded miss.

## Round 2, 2026-12-27

**Plan:** Longer probes, or none while older waiters exist; Replay the linked control; original cutoff not recorded.

**Do:** [result](../primitives.md#concrete-send-and-receive-futures); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Both made channels with several producers slower or their tails longer.

**Act:** [Decision 0038](../decisions.md#decisions) closes this approach; Repeat only with a change that addresses the recorded miss.

## Round 1, 2026-12-27

**Plan:** Probe a channel of capacity one before waiting; use the workload and limit in the linked record.

**Do:** [measurement](../primitives.md#capacity-one-retry-cost); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** It avoids sleep and wake cycles while the peer is active.

**Act:** [Decision 0037](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
