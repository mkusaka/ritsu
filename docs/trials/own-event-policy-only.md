# Explain busy-worker misses with event policy alone

- Board ID: `own-event-policy-only`; latest stage: Rejected.
- Rounds: 1; latest result: 47/48 pairs still over twice lazy p99.
- Next: Price child service apart from event coverage.

## Round 1, 2026-12-31

**Plan:** Explain busy-worker misses with event policy alone; Give all sockets free event coverage; reject if child service alone misses.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/83cc42e87bbfb247a8af38977674ac1f5736605a9af4cf444e0f9d3783d7e645/docs/own-busy.md); see the report for the matched control, hosts, revision and toolchain.

**Check:** 47/48 pairs still over twice lazy p99.

**Act:** Rejected; Price child service apart from event coverage.

Archived branch evidence: `origin/perf/own-queues-busy` at [`83cc42e8`](https://github.com/mkusaka/ritsu/commit/83cc42e87bbfb247a8af38977674ac1f5736605a9af4cf444e0f9d3783d7e645).
