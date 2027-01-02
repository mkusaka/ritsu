# Check a busy local event queue after 50 µs or 32 turns

- Board ID: `busy-poll-interval`; latest stage: Adopted.
- Rounds: 3; latest result: 50 µs maximum until the next look target.
- Next: Recheck on the next change to this workload.

## Round 3, 2026-12-30

**Plan:** Check a busy local event queue after 50 µs or 32 turns; Replay the linked control; original cutoff not recorded.

**Do:** [Local executor](../local-executor-new-core.md), [regression](../../crates/ritsu-core-proto/src/executor.rs); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Counting alone skipped the first look after a 50 µs turn; use the worker threshold once the queue exists.

**Act:** [Decision 0320](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 2, 2026-12-27

**Plan:** A busy worker looks for events after 50 µs or 255 turns; use the workload and limit in the linked record.

**Do:** [details](../decisions/0015-look-interval.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** A bound in time holds for long turns, and 25 or 100 µs were not better on both machines.

**Act:** [Decision 0015](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.

## Round 1, 2026-12-27

**Plan:** A busy worker looks for events after 32 turns; use the workload and limit in the linked record.

**Do:** [details](../decisions/0015-look-interval.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** With long turns an event waited for up to 32 of them.

**Act:** [Decision 0014](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.
