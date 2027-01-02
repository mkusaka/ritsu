# Combine a checked self-wait and in-poll offers

- Board ID: `sleep-self-wait`; latest stage: Rejected as a replacement; included in the candidate-3 base.
- Rounds: 3; latest result: 2.108/2.104 serial calls per sleep; x86-64 100-sleeper CPU 1.152× base.
- Next: `timer-service`; keep the accepted comparison base separate from replacement.

## Round 3, 2027-01-02

**Plan:** Keep timerfd and the checked offer gates in the shared comparison base, then price serial/100-sleeper cells, echo and depth separately.

**Do:** [Sleep report](https://github.com/mkusaka/ritsu/blob/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb/docs/sleep-gate.md#burst-and-depth).

**Check:** Serial calls 2.108/2.104 passed; x86 CPU at 100 was 1.152× base and one serial p99 window was 105 µs.

**Act:** Reject promotion on this evidence. The integrator selected `39c8cbef` as the [candidate-3 base only](https://github.com/mkusaka/ritsu/blob/3d75a01983efb711bb6a0f122e0f6d45fbe44b0f21d6711e5b6661fbe42e1337/docs/sleep-gate.md#candidate-base-only), with no change to the default or replacement criteria.

## Round 2, 2027-01-02

**Plan:** Use timerfd and repair the singleton offer; assess concurrent sleep and echo, not just the one-timer control.

**Do:** [Sleep report](https://github.com/mkusaka/ritsu/blob/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb/docs/sleep-parts.md#ten-host-results); five hosts per architecture.

**Check:** Serial CPU beat Tokio but concurrent CPU and the ARM burst cells still missed.

**Act:** Reject the combination; keep timerfd as a matched comparison clock.

## Round 1, 2027-01-02

**Plan:** Use the polling task’s own deadline for checked park and offer runnable work before the next poll. Target concurrent p99 ≤100 µs.

**Do:** [Six-host results](https://github.com/mkusaka/ritsu/blob/353112903f773b96d241fd5ce613a0067c5d4b3cf5facabb99836a046378645b/docs/sleep-floor.md#six-host-results).

**Check:** 100-sleeper p99 reached 117/105 µs on x86/ARM despite much lower serial calls.

**Act:** Reject the self-wait arm as a replacement; isolate the wait clock and help rules.

Archived branch evidence: `origin/exp/sleep-floor` at [`a7f2c7c1`](https://github.com/mkusaka/ritsu/commit/a7f2c7c15a461f474fcb9af0f0894a2d14d8b0598aa6f7033f17a514ab8ee7fb).
