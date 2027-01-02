# Functions that take a future by value store it once

- Board ID: `future-owned-once`; latest stage: Adopted.
- Rounds: 2; latest result: 1.1 KiB vs 2.1 KiB for a timeout wrapping a 1 KiB future; nesting repeated the cost.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-27

**Plan:** Functions that take a future by value store it once; Count suspended wrappers, not just the ready branch; keep cancellation behavior.

**Do:** [details](../decisions/0082-futures-stored-once.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** An async function keeps the argument beside the pinned copy, so each level of nesting doubled a task, up to 6 times for select! and shield.

**Act:** [Decision 0082](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-27

**Plan:** Time limits and unmetered futures are structs that store the operation once, and timeout_at accepts no deadline; use the workload and limit in the linked record.

**Do:** [limits](../../crates/ritsu/tests/limits.rs); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** A timeout of a 1 KiB future takes 1.1 in place of 2.1 KiB, so ritsu-ws no longer needs copies of both, while its own futures grow by at most 32 bytes.

**Act:** [Decision 0067](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
