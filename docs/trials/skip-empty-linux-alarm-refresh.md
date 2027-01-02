# Skip updating the Linux alarm when the inspected timer set is empty

- Board ID: `skip-empty-linux-alarm-refresh`; latest stage: Parked.
- Rounds: 1; latest result: 3,186→3,059 server Ir/reply on the forced-park fixture.
- Next: Recheck the idle and timed paths separately before adoption.

## Round 1, 2026-12-31

**Plan:** Skip updating the Linux alarm when the inspected timer set is empty; Plant a newly inserted earlier timer; reject a lost alarm or delayed help.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/41591ce1c8f8afde64e89db6365647609946c24490bcec779633105938335cec/docs/echo-cost.md#three-cuts-on-the-joined-arm); see the report for the matched control, hosts, revision and toolchain.

**Check:** 3,186→3,059 server Ir/reply on the forced-park fixture.

**Act:** Parked; Recheck the idle and timed paths separately before adoption.

Archived branch evidence: `origin/perf/echo-cost` at [`41591ce1`](https://github.com/mkusaka/ritsu/commit/41591ce1c8f8afde64e89db6365647609946c24490bcec779633105938335cec).
