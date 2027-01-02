# Reuse the pinned H1 handler box on ready requests

- Board ID: `h1-reuse-handler-slot`; latest stage: Rejected.
- Rounds: 1; latest result: +16 idle bytes/connection.
- Next: Separate a pending idle read from ready trains.

## Round 1, 2027-01-02

**Plan:** Reuse the pinned H1 handler box on ready requests; Require one guaranteed allocation saved and no idle growth.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md#local-results-and-disposition); see the report for the matched control, hosts, revision and toolchain.

**Check:** +16 idle bytes/connection.

**Act:** Rejected; Separate a pending idle read from ready trains.

Archived branch evidence: `origin/perf/h1-allocations` at [`c530ee09`](https://github.com/mkusaka/ritsu/commit/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b).
