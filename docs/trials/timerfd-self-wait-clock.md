# Use timerfd instead of the short epoll timeout for the self-wait clock

- Board ID: `timerfd-self-wait-clock`; latest stage: Adopted as comparison only.
- Rounds: 1; latest result: ≈49 µs recovered serial p99.
- Next: Reuse comparison clock; do not treat `sleep-self-wait` as qualified.

## Round 1, 2027-01-02

**Plan:** Use timerfd instead of the short epoll timeout for the self-wait clock; Require ≤2.7 calls/sleep; separately reject concurrent regressions.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb/docs/sleep-parts.md#clock-choice); see the report for the matched control, hosts, revision and toolchain.

**Check:** ≈49 µs recovered serial p99.

**Act:** Adopted as comparison only; Reuse comparison clock; do not treat `sleep-self-wait` as qualified.

Archived branch evidence: `origin/exp/sleep-floor` at [`a7f2c7c1`](https://github.com/mkusaka/ritsu/commit/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb).
