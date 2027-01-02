# An edge wakes all operations that wait on a side of a source in the prototype

- Board ID: `one-recipient-readiness`; latest stage: Adopted.
- Rounds: 2; latest result: 4 receivers used no more attempts in the trial.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-28

**Plan:** An edge wakes all operations that wait on a side of a source in the prototype; Replay the linked control; original cutoff not recorded.

**Do:** [several operations](../task-core-prototype.md#several-operations-on-one-source); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** If only one is woken and its task keeps it without polling, the data stays from the others without a bound, and only a timer could end that. Four receivers on macOS then need 1.54 attempts for a datagram and not 1.31.

**Act:** [Decision 0141](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-28

**Plan:** An edge wakes the longest waiting operation of a source in the prototype, and that one passes the turn on; use the workload and limit in the linked record.

**Do:** [several operations](../task-core-prototype.md#several-operations-on-one-source); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Waking all costs a wake and a failed system call for each receiver, and four receivers now need no more attempts for a datagram than one.

**Act:** [Decision 0138](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.
