# Avoid cloning the driver observer for a nonblocking H2 join

- Board ID: `h2-arc-nonblocking-join`; latest stage: Rejected.
- Rounds: 1; latest result: +881 RMWs in a window.
- Next: Revisit only if an isolated join cut clears duplicate spread.

## Round 1, 2027-01-03

**Plan:** Avoid cloning the driver observer for a nonblocking H2 join; Reject an increase outside the control spread on paired fixed uploads.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899/docs/http2-upload-2.md#arc-pilot-results); see the report for the matched control, hosts, revision and toolchain.

**Check:** +881 RMWs in a window.

**Act:** Rejected; Revisit only if an isolated join cut clears duplicate spread.

Archived branch evidence: `origin/perf/http2-upload-2` at [`6cdb4734`](https://github.com/mkusaka/ritsu/commit/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899).
