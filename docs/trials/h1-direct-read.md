# Read a large HTTP/1.1 body directly into its caller slice

- Board ID: `h1-direct-read`; latest stage: Rejected · decision 0610.
- Rounds: 2; latest result: +77 live B at the high end per slow chunked peer.
- Next: Revisit only with no retained live-heap or small-request cost.

## Round 2, 2027-01-02

**Plan:** Test only HTTP/1 bounded payload reads against the unchanged parser and timeout behavior. Use both architectures and exact heap/count controls.

**Do:** [Paired screen](../h1-direct-body.md#results-drop-the-direct-read).

**Check:** Only ARM64 fixed plaintext passed timing; x86 held heap rose 49–77 B per slow chunked peer.

**Act:** [Decision 0610](../decisions.md#decisions) retains the buffered path; reconsider only without idle/held or small-request count regressions.

## Round 1, 2027-01-02

**Plan:** Start with direct body reads and bounded WebSocket data windows; distinguish transport calls from CPU and instructions.

**Do:** [Upload pilot](https://github.com/mkusaka/ritsu/blob/ebb8936bbcfb13039223f1007fd7e14cfa061d06e39b4b3e78474adef9c07bf6/docs/upload-reads.md#pilot-results-and-verdict).

**Check:** TCP reads fell 71–80% in plaintext, but small counts grew and a valid x64 TLS p99 grew 11.2%.

**Act:** Reject the joint port; isolate bounded direct H1 reads.

Archived branch evidence: `origin/perf/upload-reads` at [`ebb8936b`](https://github.com/mkusaka/ritsu/commit/ebb8936bbcfb13039223f1007fd7e14cfa061d06e39b4b3e78474adef9c07bf6).
