# Cap task takers at startup parallelism

- Board ID: `startup-worker-permits`; latest stage: Rejected.
- Rounds: 1; latest result: 216 µs held-tail limit.
- Next: Require a permit that can be bypassed promptly when the holder blocks.

## Round 1, 2026-12-31

**Plan:** Cap task takers at startup parallelism; Hold the only permit behind a blocked poll; reject missed help under changing quotas.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/bb3eb7ec42e76726f174eb4b208139f98743cb26575b10d5d10a76ea2037acb9/docs/few-cpus.md); see the report for the matched control, hosts, revision and toolchain.

**Check:** 216 µs held-tail limit.

**Act:** Rejected; Require a permit that can be bypassed promptly when the holder blocks.

Archived branch evidence: `origin/perf/more-workers-than-cpus` at [`bb3eb7ec`](https://github.com/mkusaka/ritsu/commit/bb3eb7ec42e76726f174eb4b208139f98743cb26575b10d5d10a76ea2037acb9).
