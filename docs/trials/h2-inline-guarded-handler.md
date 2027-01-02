# Inline the guarded H2 handler

- Board ID: `h2-inline-guarded-handler`; latest stage: Rejected.
- Rounds: 1; latest result: 14,104 B largest captured spawn-path frame.
- Next: Require a smaller frame and unchanged exact work.

## Round 1, 2027-01-03

**Plan:** Inline the guarded H2 handler; Reject instruction or stack growth alongside parked heap savings.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899/docs/http2-upload-2.md#arc-pilot-results); see the report for the matched control, hosts, revision and toolchain.

**Check:** 14,104 B largest captured spawn-path frame.

**Act:** Rejected; Require a smaller frame and unchanged exact work.

Archived branch evidence: `origin/perf/http2-upload-2` at [`6cdb4734`](https://github.com/mkusaka/ritsu/commit/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899).
