# Share fixed HTTP/1.1 Content-Type records

- Board ID: `h1-content-type`; latest stage: Running · `perf/h1-allocations`.
- Rounds: 3; latest result: −49 requested B/text reply in local counts; qualifying timing not recorded.
- Next: Qualify the exact change on hosted runs before merging.

## Round 3, 2027-01-02

**Plan:** Measure fixed completions rather than time-window results: 32 warm batches, 8,192 measured replies/process, six alternating pairs.

**Do:** [Raw pairs](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/perf/http1-allocations-local.csv).

**Check:** Control-only CPU spread was 69–492 µs per text reply; qualifying timing not recorded.

**Act:** Screen the exact literal change on hosted runners before merging.

## Round 2, 2027-01-02

**Plan:** Move from exact counts to the hosted screen peer in one local guest; keep the server CPU clock and peer limits.

**Do:** [Timing receipts](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md#local-results-and-disposition).

**Check:** Timing windows or peer validity failed; qualifying CPU/p99 not recorded.

**Act:** Use a fixed-completion run as a diagnostic, not a vote.

## Round 1, 2027-01-02

**Plan:** Use a packed literal for fixed Content-Type; compare the isolated change to metered `f8ac0e85` on stable 1.101.0.

**Do:** [Local counts](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md#local-results-and-disposition).

**Check:** One allocation and 49 requested B saved per fixed text reply, idle census unchanged.

**Act:** Carry only the literal into the hosted CPU/p99 screen.

Archived branch evidence: `origin/perf/h1-allocations` at [`c530ee09`](https://github.com/mkusaka/ritsu/commit/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b).
