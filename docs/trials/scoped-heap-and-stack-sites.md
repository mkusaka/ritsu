# Check recorded heap sites and sample worker poll watermarks

- Board ID: `scoped-heap-and-stack-sites`; latest stage: Parked.
- Rounds: 2; latest result: 37,056 B observed stack watermark (not a bound).
- Next: Resume only when the linked qualification gap can be tested.

## Round 2, 2027-01-02

**Plan:** Check recorded heap sites and sample worker poll watermarks; Replay the linked control; original cutoff not recorded.

**Do:** [Heap sites](../memory-assertions.md#heap-sites-on-hot-paths), [stack evidence](../memory-assertions.md#stack-evidence-not-a-proof-of-an-upper-bound); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The warmed HTTP/1.1 and spawn fixtures distinguish five request sites and five macOS spawn sites, but the 37,056-byte optimized stack observation does not bound worker requirements.

**Act:** [Decision 0525](../decisions.md#decisions) records this round as parked; Resume only when the linked qualification gap can be tested.

## Round 1, 2027-01-02

**Plan:** Check heap budgets with a test-only scoped allocator; use the workload and limit in the linked record.

**Do:** [Memory assertions trial](../memory-assertions.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** A named window needs to distinguish an unrelated test thread from an explicitly measured worker and account for the block even if another thread frees it.

**Act:** [Decision 0524](../decisions.md#decisions) records this round as parked; later evidence: see the next round.
