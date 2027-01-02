# Register adopted moving TCP only on a miss

- Board ID: `lazy-adopt-registration`; latest stage: Rejected.
- Rounds: 1; latest result: +6.5% median H1 CPU on N2.
- Next: Keep eager error reporting; revisit only if first-poll registration wakes fall.

## Round 1, 2027-01-03

**Plan:** Register adopted moving TCP only on a miss; Pair TCP fresh connections with eager registration; reject a CPU regression.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/docs/fresh-lifecycle.md#registration-trial-rejected); see the report for the matched control, hosts, revision and toolchain.

**Check:** +6.5% median H1 CPU on N2.

**Act:** Rejected; Keep eager error reporting; revisit only if first-poll registration wakes fall.

Archived branch evidence: `origin/exp/stage2-attribution` at [`1a91f43c`](https://github.com/mkusaka/ritsu/commit/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e).
