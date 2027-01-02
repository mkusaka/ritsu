# Keep the H2 mailbox wait over other turns

- Board ID: `h2-retain-mailbox-wait`; latest stage: Rejected.
- Rounds: 1; latest result: 2/3 windows grew in instructions.
- Next: Revisit only when unrelated wakes are isolated.

## Round 1, 2027-01-03

**Plan:** Keep the H2 mailbox wait over other turns; Reject exact growth or a changing direction across pairs.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899/docs/http2-upload-2.md#arc-pilot-results); see the report for the matched control, hosts, revision and toolchain.

**Check:** 2/3 windows grew in instructions.

**Act:** Rejected; Revisit only when unrelated wakes are isolated.

Archived branch evidence: `origin/perf/http2-upload-2` at [`6cdb4734`](https://github.com/mkusaka/ritsu/commit/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899).
