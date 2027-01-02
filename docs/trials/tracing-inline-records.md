# Store application records inline only for the tracing bridge

- Board ID: `tracing-inline-records`; latest stage: Parked.
- Rounds: 2; latest result: 0.81 µs warmed median after six fewer allocations per span.
- Next: Resume only when the linked qualification gap can be tested.

## Round 2, 2027-01-02

**Plan:** Store application records inline only for the tracing bridge; Reject a warmed span above 0.5 µs or any change to disabled span cost and privacy filtering.

**Do:** [Span costs](../runtime-debug.md#use-tracing-not-a-second-span-api); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Inline ring entries removed six allocations per warmed span and reduced the local median to 0.81 µs, still above 0.5 µs, without changing the runtime-only screen's record type.

**Act:** [Decision 0600](../decisions.md#decisions) records this round as parked; Resume only when the linked qualification gap can be tested.

## Round 1, 2027-01-02

**Plan:** Bridge tracing instead of defining another span API; use the workload and limit in the linked record.

**Do:** [Application spans](../runtime-debug.md#use-tracing-not-a-second-span-api); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Disabled spans cost about 3 ns without allocations and context survives actual migration and cancellation, while the privacy-filtered bridge remains opt-in because each recorded span boundary currently allocates.

**Act:** [Decision 0598](../decisions.md#decisions) records this round as parked; later evidence: see the next round.
