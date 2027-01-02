# Pin echo tasks to the accepting worker for ARM64 CPU

- Board ID: `pin-echo-task`; latest stage: Rejected.
- Rounds: 1; latest result: 100 ms held-child p99.
- Next: Keep immediately stealable work; `queue-visits`.

## Round 1, 2027-01-03

**Plan:** Pin echo tasks to the accepting worker for ARM64 CPU; Paired burst and held probe; reject held p99 >3 ms.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/0aa45dda5d7f72034251324bd102b4dc51e4927b89697256f4e6e092716bf139/docs/tokio-burst-gap.md#round-four-where-the-cpu-goes); see the report for the matched control, hosts, revision and toolchain.

**Check:** 100 ms held-child p99.

**Act:** Rejected; Keep immediately stealable work; `queue-visits`.

Archived branch evidence: `origin/exp/tokio-burst-gap` at [`0aa45dda`](https://github.com/mkusaka/ritsu/commit/0aa45dda5d7f72034251324bd102b4dc51e4927b89697256f4e6e092716bf139).
