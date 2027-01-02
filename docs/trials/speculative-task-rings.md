# Call a sleeper only for work that is left after one more turn

- Board ID: `speculative-task-rings`; latest stage: Rejected.
- Rounds: 2; latest result: 640 ns/spawn with every enqueue offered.
- Next: Repeat only with a change that addresses the recorded miss.

## Round 2, 2026-12-28

**Plan:** Call a sleeper only for work that is left after one more turn; Replay the linked control; original cutoff not recorded.

**Do:** [options](../task-core-prototype.md#who-helps-a-long-poll); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** It changed nothing with one event queue for the runtime.

**Act:** [Decision 0096](../decisions.md#decisions) closes this approach; Repeat only with a change that addresses the recorded miss.

## Round 1, 2026-12-28

**Plan:** Wake a sleeper for every task that is queued during a turn; use the workload and limit in the linked record.

**Do:** [options](../task-core-prototype.md#who-helps-a-long-poll); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** A waiting task is served after 28 µs in place of 1.06 ms at p99, but a spawn takes 640 ns in place of 247.

**Act:** [Decision 0095](../decisions.md#decisions) closes this approach; later evidence: see the next round.
