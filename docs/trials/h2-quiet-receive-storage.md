# Reclaim quiet HTTP/2 receive storage while handlers are parked

- Board ID: `h2-quiet-receive-storage`; latest stage: Rejected.
- Rounds: 1; latest result: +3.01% immediate parked RSS on one clear host.
- Next: Do not use returned quiet bytes to excuse the receiving peak.

## Round 1, 2027-01-03

**Plan:** Reclaim quiet HTTP/2 receive storage while handlers are parked; Compare immediate and quiet-held memory; reject >3% immediate RSS growth.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899/docs/http2-upload-2.md#ten-host-verdict); see the report for the matched control, hosts, revision and toolchain.

**Check:** +3.01% immediate parked RSS on one clear host.

**Act:** Rejected; Do not use returned quiet bytes to excuse the receiving peak.

Archived branch evidence: `origin/perf/http2-upload-2` at [`6cdb4734`](https://github.com/mkusaka/ritsu/commit/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899).
