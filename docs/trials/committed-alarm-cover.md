# Use the committed shared event wait as alarm cover

- Board ID: `committed-alarm-cover`; latest stage: Rejected.
- Rounds: 1; latest result: 8.302 calls per 1 ms sleep on x86-64.
- Next: Revisit only with fewer calls and the same independent alarm coverage.

## Round 1, 2027-01-02

**Plan:** Use the committed shared event wait as alarm cover; Reject above 2.7 serial calls/sleep or loss of timer/help coverage.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb/docs/task-core-swap-checks.md#event-waiter-alarm-cover-pilot); see the report for the matched control, hosts, revision and toolchain.

**Check:** 8.302 calls per 1 ms sleep on x86-64.

**Act:** Rejected; Revisit only with fewer calls and the same independent alarm coverage.

Archived branch evidence: `origin/exp/sleep-floor` at [`a7f2c7c1`](https://github.com/mkusaka/ritsu/commit/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb).
