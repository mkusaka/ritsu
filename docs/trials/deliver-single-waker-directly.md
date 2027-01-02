# Bypass the waker drain for a single target

- Board ID: `deliver-single-waker-directly`; latest stage: Parked.
- Rounds: 1; latest result: 3,059→3,050 server Ir/reply on the forced-park fixture.
- Next: Do not infer an ordinary echo timing win from the exclusive count.

## Round 1, 2026-12-31

**Plan:** Bypass the waker drain for a single target; Recheck without changed delivery and outside the forced-park workload.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/41591ce1c8f8afde64e89db6365647609946c24490bcec779633105938335cec/docs/echo-cost.md#three-cuts-on-the-joined-arm); see the report for the matched control, hosts, revision and toolchain.

**Check:** 3,059→3,050 server Ir/reply on the forced-park fixture.

**Act:** Parked; Do not infer an ordinary echo timing win from the exclusive count.

Archived branch evidence: `origin/perf/echo-cost` at [`41591ce1`](https://github.com/mkusaka/ritsu/commit/41591ce1c8f8afde64e89db6365647609946c24490bcec779633105938335cec).
