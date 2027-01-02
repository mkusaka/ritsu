# Count sleepers only after all tasks advance

- Board ID: `concurrent-sleep-window`; latest stage: Adopted.
- Rounds: 1; latest result: not recorded.
- Next: Use the reconciled steady window, not launch or drain calls.

## Round 1, 2027-01-02

**Plan:** Count sleepers only after all tasks advance; Reject a selected window without progress by every sleeper.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb/docs/sleep-gate.md#screen-fixed-before-dispatch); see the report for the matched control, hosts, revision and toolchain.

**Check:** Numerical result: not recorded; see the linked comparison.

**Act:** Adopted; Use the reconciled steady window, not launch or drain calls.

Archived branch evidence: `origin/exp/sleep-floor` at [`a7f2c7c1`](https://github.com/mkusaka/ritsu/commit/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb).
