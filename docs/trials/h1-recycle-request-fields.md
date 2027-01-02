# Return H1 target and packed fields to the parser after an exchange

- Board ID: `h1-recycle-request-fields`; latest stage: Rejected.
- Rounds: 1; latest result: +88 idle bytes/connection.
- Next: Require scratch that leaves no idle frame enlargement.

## Round 1, 2027-01-02

**Plan:** Return H1 target and packed fields to the parser after an exchange; Reject retained per-connection growth even when buffers are released.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md#local-results-and-disposition); see the report for the matched control, hosts, revision and toolchain.

**Check:** +88 idle bytes/connection.

**Act:** Rejected; Require scratch that leaves no idle frame enlargement.

Archived branch evidence: `origin/perf/h1-allocations` at [`c530ee09`](https://github.com/mkusaka/ritsu/commit/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b).
