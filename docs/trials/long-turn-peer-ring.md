# Ring a parked peer at a long compute boundary

- Board ID: `long-turn-peer-ring`; latest stage: Rejected.
- Rounds: 1; latest result: 276 µs shared p99 even with runnable wait removed.
- Next: Address kernel and service time before changing the ring.

## Round 1, 2026-12-31

**Plan:** Ring a parked peer at a long compute boundary; Replay scheduling with zero runnable wait; reject if the present tail is still out of reach.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/aa0fc7798c8e4930a18f9bfcfe29cf7ef7c857be9149dafafbbe5fc82fa0d43f/docs/one-cpu-handoff.md); see the report for the matched control, hosts, revision and toolchain.

**Check:** 276 µs shared p99 even with runnable wait removed.

**Act:** Rejected; Address kernel and service time before changing the ring.

Archived branch evidence: `origin/perf/one-cpu-placement` at [`aa0fc779`](https://github.com/mkusaka/ritsu/commit/aa0fc7798c8e4930a18f9bfcfe29cf7ef7c857be9149dafafbbe5fc82fa0d43f).
