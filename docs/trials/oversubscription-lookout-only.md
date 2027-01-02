# Leave oversubscribed work offers to the lookout

- Board ID: `oversubscription-lookout-only`; latest stage: Rejected.
- Rounds: 1; latest result: 8.6 ms shared p99 beside a blocked worker.
- Next: Require an immediate free-worker help path.

## Round 1, 2026-12-31

**Plan:** Leave oversubscribed work offers to the lookout; Replay one CPU and held help; reject >3 ms held p99.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/3a7a2ba89885fd75b6adce55bed4065e033f10a45d84b0d51054bacd8f149c24/docs/one-cpu-tail.md#repair-trial); see the report for the matched control, hosts, revision and toolchain.

**Check:** 8.6 ms shared p99 beside a blocked worker.

**Act:** Rejected; Require an immediate free-worker help path.

Archived branch evidence: `origin/perf/one-cpu-tail` at [`3a7a2ba8`](https://github.com/mkusaka/ritsu/commit/3a7a2ba89885fd75b6adce55bed4065e033f10a45d84b0d51054bacd8f149c24).
