# Adaptive lookout: fast looks have a budget

This bound does not apply to the [fixed active interval](task-core-idle.md#one-active-clock-trial)
of this branch's shared replacement candidate. Its per-worker layout still uses `Cadence`.

For every finite prefix from startup, let `T` be elapsed virtual milliseconds,
`L` the number of looks (including the rest decision, excluding stop), `F` the
number of looks with at least one confirmed find, and `H` the configured hold.
The [executable induction](../crates/ritsu-core-proto/proofs/lookout_budget.rs)
checks, for every `u8` hold including zero:

```text
11 L ≤ 2 T + 9 H F + 9
L ≤ T/10 + 9 T/110 + (9/11) H F + 9/11
```

`T/10` is the slow budget. `9 T/110` is the most retries can add to that
rate: a slow 10 ms look can pay for one 1 ms confirmation, or two looks in
11 ms. The bound pessimistically allows that rate over the whole trace, even
through idle and held intervals. `9/11` is the startup credit. No observation
sequence, frequency of retries, or worker behavior is assumed in the budget.
Each poll of the condition variable is not a look.

The [earlier confirmation trial](lookout-confirmation.md) checks the same
inequality in µs (multiply both sides by 1,000). The stronger invariant puts
`9 × (remaining hold + short-tick credit) + 2 × saved` on the left in ms.
A slow look earns 9 units after paying for itself; a 1 ms look spends 9.
A 750 or 150 µs held look also spends one saved unit worth 2, covering
its extra 0.5 or 1.7. Four can be banked (not accumulated) from an unused
slow surplus, an unspent held tick at renewal, or rest that expires a held
tick or lasts ≥9 ms. In the latter case 18 covers both 9 for the rearm and
8 for the bank. Saved units cannot create a look or renew the hold.
A confirmed look deposits at most `9H` from the find. Only confirmed looks set
or renew the hold; absent a find, a positive hold decreases at each look.
A rest ages the remainder down, and a cold rearm can buy a short baseline
only after at least 9 ms of elapsed rest. Timed waits and the elapsed time
charged to rest do not overlap: the loop starts the rest clock at the rest
look and resets the timed wait clock on rearm. The proof sums the requested
waits and whole milliseconds charged for rest, a lower bound on `T`.

## Why the clock changed

A fixed budget for *every* hold was not true of the previous clock (
`5dd71570`). With `H=1`, a find at 10 ms could be followed by a changed
turn at 11 (last held look) and another find at 12 (unfunded confirmation).
Repeating those two observations gives two looks per 2 ms with one find per
pair, above the bound even at the looser rate `2T/11 + H F + O(1)`. Also,
with `H=2`, two all-asleep held looks could be followed by an immediate
short rearm and a find; the rearm was free regardless of the rest length.
The first repair alone is insufficient. The clock now spends hold units
without granting a second credit on demotion, and charges cold rearm to
elapsed rest. An unexpired hold still permits fast rearm, and ordinary long
idle still gets a 1 ms baseline. If the first observation of a lasting stall
uses the last held tick, confirmation can now take the slow interval.

The rule for rearming applies to the opt-in `adaptive-lookout` only. The fixed
clock of the default build still takes its first look 1 ms after every rest,
because [two full waits left no margin](task-core-blocked.md) for the 20 ms
rescue of a runtime whose workers are all blocked. The unit test
`the_fixed_clock_looks_early_after_every_rest` holds these intervals, not
the delivery time. The budget above does not cover it. In the opt-in clock a
rest below 9 ms with an expired hold puts that rescue at 20 ms plus the look,
which is past the target. This is open in the [trial](adaptive-lookout.md).

## Temporal properties and the boundary

The [verus-tla proof](../crates/verus-async/temporal/lookout.rs) checks the
following on arbitrary suffixes:

| Suffix premise | Eventually and thereafter |
| --- | --- |
| No look confirms any find | Hold exhausted, or the lookout stopped. Retries may still buy isolated confirmation ticks. While resting, the proof counts the logically aged hold, not the untouched byte. |
| Every worker remains asleep | No more looks: the lookout rests or stops. There are at most two further look decisions after any already requested resumption. |
| An adaptive mixed sample keeps a spare sleeper and observes the same awake owner, same turn, and a movable hint, with no shutdown | The designated stall is confirmed. At most two samples are needed after the monitored clock is active. Confirmation is an offer decision, not successful theft or a poll. |

The projection checks the real `State`, `Cadence`, and `waiting_work`
functions, with other workers' sample results unconstrained except by the
gate. The [delivery cut check](../scripts/duty-proof.py) pins the loop's wait,
sample, observation swap, aging, and wake call sites. Weak fairness is for
service cuts, not for finds: the clock goes on (including while resting), an
armed or notified lookout eventually gets CPU and can take the gate, and
callbacks return. Retries can be consecutive and unbounded. A real stall
must become a persistent observation; visibility or non-wrapping of the
relaxed turn and movable hints is not independently proved here.

The proofs do not establish real-time deadlines, CPU cost, OS wake delivery
or scheduling, or progress of arbitrary user code. Native tests and virtual
schedules have different evidentiary roles. The [negative controls](../scripts/lookout-control.sh)
reject retry refill, renewal on every look, and growing the remainder on
rearm at the production function contracts.
