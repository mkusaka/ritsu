# Use exact fixed-window instruction ceilings

- Board ID: `fixed-instruction-windows`; latest stage: Adopted.
- Rounds: 2; latest result: 141 x86-64 limits survived holdouts.
- Next: Recheck on the next change to this workload.

## Round 2, 2027-01-02

**Plan:** Extend the cost map with fixed-window regression limits; Replay the linked control; original cutoff not recorded.

**Do:** [Workloads and alternatives](../zero-cost-checks.md#fixed-window-operation-costs), [qualification and misses](../zero-cost-checks.md#hosted-qualification); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** All 141 x86-64 limits survived 12 held-out runs and caught four planted costs, while two ARM64 held-out runs varied and neither Gungraun nor iai-callgrind supplies the four-runner calibration or same-commit reason check.

**Act:** [Decision 0519](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-29

**Plan:** Limits for the instructions of four operations in the `counts` suite, 1% above the value of a pinned compiler; use the workload and limit in the linked record.

**Do:** [limits and trial](../zero-cost-checks.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** callgrind gave the same count within 0.1% on four hosts. ir-assert does not see atomics and brings a young macro into each test build, and a pair of machine code raised a false alarm where a call was not inlined, so both were refused as a gate.

**Act:** [Decision 0183](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
