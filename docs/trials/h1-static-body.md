# Serve static response bytes without copying to an owned vector

- Board ID: `h1-static-body`; latest stage: Parked.
- Rounds: 1; latest result: −1 scripted allocation/1 KiB reply.
- Next: Repeat the serial comparison with a valid duplicate before considering the API.

## Round 1, 2027-01-02

**Plan:** Serve static response bytes without copying to an owned vector; Require serial and idle confirmation with no instruction or live-byte growth.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md#local-results-and-disposition); see the report for the matched control, hosts, revision and toolchain.

**Check:** −1 scripted allocation/1 KiB reply.

**Act:** Parked; Repeat the serial comparison with a valid duplicate before considering the API.

Archived branch evidence: `origin/perf/h1-allocations` at [`c530ee09`](https://github.com/mkusaka/ritsu/commit/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b).
