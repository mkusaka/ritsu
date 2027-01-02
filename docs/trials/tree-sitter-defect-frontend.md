# Prune valid punctuation and noncandidate branches in the defect lint

- Board ID: `tree-sitter-defect-frontend`; latest stage: Adopted.
- Rounds: 2; latest result: 2.32 s slowest of three tuned macOS scans.
- Next: Recheck on the next change to this workload.

## Round 2, 2027-01-04

**Plan:** Prune valid punctuation and noncandidate branches in the defect lint; ≤5 s with identical diagnostics.

**Do:** [Counts and lint repair](../progress.md#2027-01-04--repair-the-night-failures-on-morning); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The macOS hosted job hit the five-second limit, not a diagnostic. Named nodes suffice for valid trees; erroneous subtrees still inspect anonymous syntax. Three local timed replays took 1.80–2.32 s with the same timeout and planted rules.

**Act:** [Decision 0643](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2027-01-02

**Plan:** Keep Tree-sitter as the single Rust syntax frontend for defect rules; use the workload and limit in the linked record.

**Do:** [Defect lint screen](../defect-lints.md#tuning-and-disposition); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Pinned Tree-sitter preserves the historical reports, detects a shadowed guard in a sixth control and rejects unsupported source syntax outside macros, with a 0.60 s local scan.

**Act:** [Decision 0512](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
