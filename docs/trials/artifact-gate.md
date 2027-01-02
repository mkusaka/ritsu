# Gate on per-path linked locks and RMWs

- Board ID: `artifact-gate`; latest stage: Rejected · decision 0548.
- Rounds: 3; latest result: 1/10 roots on both architectures.
- Next: Keep on-demand witnesses until real paths and per-operation meaning are resolved.

## Round 3, 2027-01-02

**Plan:** Replay operation-scoped queries; require ≥8/10 roots on both architectures and reject unused assumptions.

**Do:** [Second path-sensitive round](../static-cost-checks.md#two-path-sensitive-rounds).

**Check:** Only one of ten roots resolved on both architectures; task-run assumptions were unused.

**Act:** [Decision 0548](../decisions.md#decisions) keeps the checks as on-demand evidence, not a merge gate.

## Round 2, 2027-01-02

**Plan:** Separate normal, cold and unwind paths while keeping the real-root bar.

**Do:** [First path-sensitive round](../static-cost-checks.md#two-path-sensitive-rounds).

**Check:** Simple exclusive arms counted correctly, but unrelated indirect paths stayed unresolved.

**Act:** Constrain queries to the operation-linked roots before a second replay.

## Round 1, 2027-01-02

**Plan:** Test external linked-artifact assertions on real optimized functions and planted failures.

**Do:** [Artifact readout](../static-cost-checks.md#artifact-readout).

**Check:** 0/10 real x86-64 and 7/10 ARM64 policies resolved every instance and rule.

**Act:** [Decision 0505](../decisions.md#decisions) rejects the first gate.
