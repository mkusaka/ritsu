# A mutex keeps its value in a box

- Board ID: `mutex-move-into-guard`; latest stage: Adopted.
- Rounds: 2; latest result: 4× at 1 KiB with a moved value; boxed layout retained.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-27

**Plan:** A mutex keeps its value in a box; Replay the linked control; original cutoff not recorded.

**Do:** [details](../decisions/0035-mutex-storage.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** It is as fast as UnsafeCell on the lock paths and needs no unsafe code.

**Act:** [Decision 0035](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-26

**Plan:** A mutex moves its value into the guard; use the workload and limit in the linked record.

**Do:** [details](../decisions/0035-mutex-storage.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Moving cost four times as much at 1 KiB and made futures large.

**Act:** [Decision 0034](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.
