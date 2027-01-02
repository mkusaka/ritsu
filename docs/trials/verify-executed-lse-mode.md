# Verify that ARM64 compared binaries execute the same LSE mode

- Board ID: `verify-executed-lse-mode`; latest stage: Adopted.
- Rounds: 4; latest result: 5 native path controls.
- Next: Recheck on the next change to this workload.

## Round 4, 2027-01-03

**Plan:** Compare ARM64 cost windows on official Rust 1.100.0 without replacing the qualified ledger; Replay the linked control; original cutoff not recorded.

**Do:** [Native controls](../rust-version.md#scope-supported-builds-and-the-ci-receipt), [paired comparison](../zero-cost-checks.md#compare-revisions-without-updating-limits); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Five native controls distinguished outlined fast, outlined slow and inline LSE modes; require one known mode across both plain and counting builds of both revisions. The existing 95 ARM64 deny rows remain on their qualified 1.101.0 pin.

**Act:** [Decision 0589](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 3, 2027-01-02

**Plan:** Trace the actual atomic call sites instead of resolving helper names for LSE receipts; use the workload and limit in the linked record.

**Do:** [CI receipt](../rust-version.md#scope-supported-builds-and-the-ci-receipt); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** A GNU name-based receipt called a slow 4.81 ns loop `on`, so read the byte loaded by the called helper and demand that it agree with the branch actually taken.

**Act:** [Decision 0550](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.

## Round 2, 2027-01-02

**Plan:** Qualify ARM64 on portable official Rust 1.100.0 and report a current-stable confirmation; use the workload and limit in the linked record.

**Do:** [Swap rules](../task-core-swap-checks.md), [native matrix](../rust-version.md#native-matrix-results); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The 1.101.0 GNU receipts did not separate 4.81 ns and 4.18 ns loop cases, so pin the qualifying pair, require equal executed modes, and report one confirmation on then-current official stable without changing limits.

**Act:** [Decision 0549](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.

## Round 1, 2027-01-02

**Plan:** Require matching running LSE receipts for ARM64 cost-map comparisons; use the workload and limit in the linked record.

**Do:** [Native matrix](../rust-version.md#native-matrix-results); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Three helpers added 254 instructions per spawn across a compiler change, and later GNU `on` readings disagreed with slow-loop evidence, so matching receipts are necessary but not sufficient to qualify a comparison.

**Act:** [Decision 0528](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
