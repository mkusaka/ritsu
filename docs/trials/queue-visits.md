# Share exclusive queue visits across publication and inspection

- Board ID: `queue-visits`; latest stage: Running · screen specified; native result not recorded.
- Rounds: 1; latest result: Shuttle controls passed; native visit counts and timing not recorded.
- Next: Keep the smaller cut only if immediate help and recheck survive.

## Round 1, 2027-01-03

**Plan:** Try selecting during the visit: B1 local keeps the claim through selection; B2 selects a stolen task in the transfer. Require immediate help and count visits before attempting native timing.

**Do:** [Screen and Shuttle controls](https://github.com/mkusaka/ritsu/blob/0aa45dda5d7f72034251324bd102b4dc51e4927b89697256f4e6e092716bf139/docs/tokio-burst-gap.md#queue-visit-screen); archive patches, stable 1.101.0 with rust-src.

**Check:** Shuttle completed 823 direct-push schedules and 71,489 steal/select/offer schedules; both planted defects lost the ring. Native visit and CPU results: not recorded.

**Act:** Do not rebuild the last-worker hint; time only a cut that saves actual visits and keeps held help.

Archived branch evidence: `origin/exp/tokio-burst-gap` at [`0aa45dda`](https://github.com/mkusaka/ritsu/commit/0aa45dda5d7f72034251324bd102b4dc51e4927b89697256f4e6e092716bf139).
