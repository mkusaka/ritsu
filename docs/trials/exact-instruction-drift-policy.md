# Price compiler instruction drift without quietly resetting limits

- Board ID: `exact-instruction-drift-policy`; latest stage: Adopted.
- Rounds: 2; latest result: 2% denial boundary with warnings below it.
- Next: Recheck on the next change to this workload.

## Round 2, 2027-01-04

**Plan:** Warn on any instruction increase and deny above 2% without rebasing; Replay the linked control; original cutoff not recorded.

**Do:** [Policy and replay](../zero-cost-checks.md#instruction-warnings-and-the-2-denial-threshold); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Five historical compiler-only increases (spawn +0.08%, broadcast +0.33%, H2 +0.20%, notify +1.78%, H2 drop glue +0.64%) consumed full Checks rounds; the useful WebSocket clock catch was +6.57%. The replay preserves that denial and all four planted faults on their exact counters. Restore four instruction values; a future raise still needs a reason.

**Act:** [Decision 0641](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2027-01-03

**Plan:** Record the three qualified x86-64 instruction totals for the night train; use the workload and limit in the linked record.

**Do:** [Source attribution and receipts](../progress.md#2027-01-03--preserve-pending-write-order-and-requalify-night-counts); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Broadcast has +32 in the cooperative poll wrapper; notify has +260 net across B-tree and poll helpers; H2 has +144 in the fixture's stream body. Four distinct x86-64 boots and 32 held-out launches agree. Preserve the original work and keep zero tolerance, all other ceilings, and the ARM64 ledger.

**Act:** [Decision 0620](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
