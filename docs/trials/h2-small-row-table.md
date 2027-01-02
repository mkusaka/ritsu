# Start with fewer allocated HTTP/2 stream rows

- Board ID: `h2-small-row-table`; latest stage: Rejected.
- Rounds: 2; latest result: +176 instructions/ARM64 stream window in the 16-row arm.
- Next: Only reconsider with a table representation that clears the exact guard.

## Round 2, 2027-01-03

**Plan:** Start with fewer allocated HTTP/2 stream rows; Check clear duplex and exact stream counts before RSS timing; reject any count growth.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899/docs/http2-upload-2.md#follow-up-verdict); see the report for the matched control, hosts, revision and toolchain.

**Check:** +176 instructions/ARM64 stream window in the 16-row arm.

**Act:** Rejected; Only reconsider with a table representation that clears the exact guard.

## Round 1, 2027-01-03

**Plan:** Try four rows before growth, retaining the same stream cap and timing matrix.

**Do:** [Ten-host report](https://github.com/mkusaka/ritsu/blob/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899/docs/http2-upload-2.md#ten-host-verdict).

**Check:** The smaller table missed a timing limit; see the per-host receipts.

**Act:** Do not qualify four rows; screen 16 rows separately.

Archived branch evidence: `origin/perf/http2-upload-2` at [`6cdb4734`](https://github.com/mkusaka/ritsu/commit/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899).
