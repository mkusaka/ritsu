# Subtract the free pages of glibc from the RSS of the overload server

- Board ID: `overload-rss-minus-allocator`; latest stage: Adopted.
- Rounds: 2; latest result: 27,496 live B stayed flat in the rejected one-step guard.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-31

**Plan:** Subtract the free pages of glibc from the RSS of the overload server; Replay the linked control; original cutoff not recorded.

**Do:** [Overload census](../task-core-swap-checks.md#allocator-pages-in-the-overload-check); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** 8 MiB steps of freed response bodies stopped all three x64 hosts, one of them on the Tokio control, and can come at any drain, so no warm-up of fixed length is safe; the 1 MiB budget now applies from the first drain to RSS without free pages (at most 153 KiB in 18 ARM64 container samples, of which the old rule stops 7), and the free pages are reported next to Tokio.

**Act:** [Decision 0411](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-31

**Plan:** Gate overload drains on live heap and sustained RSS separately; use the workload and limit in the linked record.

**Do:** [Overload census](../task-core-swap-checks.md#connection-census-and-overload); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The one-step 1 MiB RSS rule rejected all three ARM64 hosts despite a flat 27,496 live bytes, so use two full warmups and keep the RSS budget alongside an 8 KiB live-growth budget checked with a 16 KiB leak.

**Act:** [Decision 0398](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.
