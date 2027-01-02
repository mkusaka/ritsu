# Require local unsafe justification in three test targets

- Board ID: `scoped-typed-clippy`; latest stage: Adopted.
- Rounds: 2; latest result: 8 planted rules exercised.
- Next: Recheck on the next change to this workload.

## Round 2, 2027-01-02

**Plan:** Require local unsafe justification in three test targets; Replay the linked control; original cutoff not recorded.

**Do:** [Typed screen](../finding-guards.md#typed-screen); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** All nine previously reported blocks in the Loom fixture and two allocator tests lacked local justification, and no operation needed changing.

**Act:** [Decision 0537](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2027-01-02

**Plan:** Deny typed peer operations only in cleared scopes; use the workload and limit in the linked record.

**Do:** [Typed screen](../finding-guards.md#typed-screen); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The compile-only control exercised all eight Clippy rules, while existing proofs and local invariants justify exceptions without adding release operations.

**Act:** [Decision 0535](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
