# Share exclusive queue visits across publication and inspection

- Board ID: `queue-visits`; latest stage: Rejected.
- Rounds: 2; latest result: both cuts count fewer visits but miss ARM64 CPU against present at both depths.
- Next: Keep the present core; no third variant or paid pilot.

## Round 2, 2027-01-03

**Plan:** Take the two cuts from the Shuttle screen to a paired native screen on the shared moving base `853ea328`. Count visit reductions separately from CPU and retain the held-help and serial-sleep guards.

**Do:** [Screen 53336067419](https://github.com/mkusaka/ritsu/actions/runs/53336067419) used one free Neoverse N2, Rust 1.101.0, Tokio 1.55.0 and ten paired starts at each depth. [Fixed workload and receipts](../tokio-burst-gap.md#round-five-fewer-visits-still-over-budget).

**Check:** At 1,000 connections B1 and B2 saved 1.211 and 1.484 visits per reply, but cost 1.152× and 1.155× present CPU. Both also missed present at 64 connections. One host can reject a design, not establish a portable ranking; x86-64 timing was not run.

**Act:** Decisions 0681 and 0682 reject the two cuts without changing any threshold.

## Round 1, 2027-01-03

**Plan:** B1 skips a speculative inspection and an unused patrol check; B2 also selects a stolen task during the destination visit. Require immediate help and count visits before attempting native timing.

**Do:** [Screen and Shuttle controls](https://github.com/mkusaka/ritsu/blob/0aa45dda5d7f72034251324bd102b4dc51e4927b89697256f4e6e092716bf139/docs/tokio-burst-gap.md#queue-visit-screen); archive patches, stable 1.101.0 with rust-src.

**Check:** Shuttle completed 823 direct-push schedules and 71,489 steal/select/offer schedules; both planted defects lost the ring. Native visit and CPU results: not recorded.

**Act:** Do not rebuild the last-worker hint; time only a cut that saves actual visits and keeps held help.

Archived branch evidence: `origin/exp/tokio-burst-gap` at [`0aa45dda`](https://github.com/mkusaka/ritsu/commit/0aa45dda5d7f72034251324bd102b4dc51e4927b89697256f4e6e092716bf139).
