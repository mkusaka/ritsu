# Require symmetric duplicate agreement for single-arrival p99 votes

- Board ID: `single-p99-duplicate-vote`; latest stage: Adopted.
- Rounds: 1; latest result: 4.72× same-binary Xeon spread in one round.
- Next: Use restart confirmation for a non-voting CPU model.

## Round 1, 2027-01-02

**Plan:** Require symmetric duplicate agreement for single-arrival p99 votes; Require both pairs within 1.10 and nine valid votes by host 20.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb/docs/task-core-swap-checks.md#single-arrival-p99-votes-for-attempt-2); see the report for the matched control, hosts, revision and toolchain.

**Check:** 4.72× same-binary Xeon spread in one round.

**Act:** Adopted; Use restart confirmation for a non-voting CPU model.

Archived branch evidence: `origin/exp/sleep-floor` at [`a7f2c7c1`](https://github.com/mkusaka/ritsu/commit/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb).
