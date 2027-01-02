# Avoid an ordered load on the owned sleep exit

- Board ID: `one-load-owned-sleep-exit`; latest stage: Parked.
- Rounds: 1; latest result: 3,265→3,186 server Ir/reply on the forced-park fixture.
- Next: Keep the isolated count result; time the production wake path before adoption.

## Round 1, 2026-12-31

**Plan:** Avoid an ordered load on the owned sleep exit; Repeat without forced park; reject any lost wake or event-role handoff.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/41591ce1c8f8afde64e89db6365647609946c24490bcec779633105938335cec/docs/echo-cost.md#three-cuts-on-the-joined-arm); see the report for the matched control, hosts, revision and toolchain.

**Check:** 3,265→3,186 server Ir/reply on the forced-park fixture.

**Act:** Parked; Keep the isolated count result; time the production wake path before adoption.

Archived branch evidence: `origin/perf/echo-cost` at [`41591ce1`](https://github.com/mkusaka/ritsu/commit/41591ce1c8f8afde64e89db6365647609946c24490bcec779633105938335cec).
