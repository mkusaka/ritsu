# Where the adaptive lookout stops being fast

This page records the original cadence and its counterexamples. The
[current budget rule](lookout-budget.md) also charges confirmation at
demotion and rearm to elapsed time; see the [updated replay](lookout-hold.md#replay-not-host-timing).

**Keep the trial open.** Eight fast looks cover the original series replay,
not every recurring stall. A series with a 15 ms period put 444 of 665
children on the slow clock. The [screen](adaptive-lookout.md) can pass
without exercising this case. Define the longest gap the series must cover
before changing the hold. No runtime, screen or acceptance limit changed.

Reproduce on the trial at `ac157c97` plus these two programs:

```sh
python3 -B perf/lookout_stress.py
mkdir -p target
rustc +stable --edition 2021 -D warnings perf/lookout_schedules.rs -o target/lookout_schedules
target/lookout_schedules
```

These are **virtual schedules**, not performance measurements or proofs.
The [Rust program](../perf/lookout_schedules.rs) uses the production
[gate, cadence and work test](../crates/ritsu-core-proto/src/runtime/arming.rs).
It models busy patrol separately. The [Python replay](../perf/lookout_stress.py)
cross-checks 201 gaps against the original replay. Help means an offer
decision, not a wake, successful steal or poll. Assume current hints, a
scheduled lookout, negligible sample cost and immediate service by a spare
unless varied below. A look counts once regardless of worker count.

## 1. The eighth empty look is a cliff

Find at 0, then no queued work through the sample at 8 ms. A fresh turn
queues a singleton just after that sample. Retry at 18, help at 19: nearly
11 ms instead of two. Starting at 7.999 ms instead gives help at 9. With a
fixed **gap from the preceding find** of 9, 15, 30 or 100 ms, every next
stall starts cold and waits 10, 4, 9 or 9 ms respectively.

Fixed **start periods** differ. Below, start one period after a seed find,
run ten active seconds and allow 11 ms to finish. Starts tied with a look
come after it. Each starts a new turn; overlapping stalls have distinct
owners. Random gaps are uniform integer microseconds from 1 to 100 ms,
seed 360. Every lasting stall was found. The last column repeats the same
starts with the owner clearing each child after 4 ms, before any tied look.

| Period (ms) | Starts | First seen after a slow wait | Looks/s | p99 / max (ms) | Finds with 4 ms stalls |
| --- | ---: | ---: | ---: | ---: | ---: |
| 9 | 1109 | 1 | 998.2 | 2 / 10 | 1107 |
| 15 | 665 | 444 | 599.7 | 10 / 10 | 0 |
| 30 | 332 | 332 | 369.6 | 11 / 11 | 0 |
| 100 | 99 | 99 | 180.9 | 11 / 11 | 0 |
| Random | 215 | 186 | 258.0 | 10.959 / 10.983 | 66 |

At 9 ms the first late decision shifts later starts into the hold. At 15 ms
a 4 ms stall can expire at confirmation, so growth triggered only by finds
can miss every opportunity to grow. No find here means no sampled rescue,
not lost work.

| Random gaps, same starts | Looks/s | p99 (ms) | Slower children than hold 8 | Finds at 4 ms |
| --- | ---: | ---: | ---: | ---: |
| Hold 8 | 258.0 | 10.959 | 0 | 66 |
| Hold 16 | 385.3 | 10.783 | 61 | 75 |
| Hold 32 | 596.8 | 10.615 | 54 | 88 |
| Hold 100 | 1000 | 1.987 | 0 | 215 |
| Double 8 to 128 on finds within 50 ms, otherwise reset to 8 | 460.0 | 10.736 | 71 | 75 |
| Double interval after >50 quiet looks, 1 ms floor | 803.2 | 10.641 | 33 | 100 |
| Same with [Go 1.24.0's 20 µs floor](https://github.com/golang/go/blob/go1.24.0/src/runtime/proc.go#L6089-L6218) | 1301.4 | 10.936 | 107 | 71 |
| Always 1 ms while active | 1000 | 1.987 | 0 | 215 |

Both doubling clocks cap at 10 ms, reset on a find and keep confirmation
within 1 ms. This borrows the backoff, not Go's syscall information.
**Only always-fast among these alternatives never loses on a lasting child**
from a common clock origin: its grid includes every hold-8 sample. It costs
1,000 rather than 100 looks/s without finds. A longer hold changes phase:
starts at 10 and 28 ms wait 9 and 10 ms under eight, 2 and **11** under
sixteen. Even hold 100 loses at 10 and 112 ms (second wait 11 vs 6).
The replay prints a two-start witness for each backoff. Smallest targeted
change: for gaps through G whole ms after a find while active, try G+1
looks (16 for 15), including ties. Do not infer pointwise improvement
outside that window or pay for it without a paired CPU check.

## 2. Capacity and CPU matter

- One blocked poll just after a slow tick with one or seven sleepers:
  retry at 10, help at 11. A second owner stalls just after 10; with the
  helper free again, decisions are at 11 and 12. A single helper that
  blocks on the first child leaves no such guarantee.
- With no sleeper, the lookout does not offer. For one busy helper, two
  consecutive blocked peers, fresh history and 100 µs turns, the first
  patrol sees only peer one. The second helps it and first sees peer two.
  The third helps peer two. With events, decisions are at 2 and 3 ms;
  without, [the clock read every 32 turns](../crates/ritsu-core-proto/src/runtime.rs)
  puts them at 6.4 and 9.6 ms. If that case needs faster help, first test
  reading the clock more often without events; a longer lookout hold cannot
  help it. These are patrol opportunities, not bounds on queued service.
- Block the sole worker, or the last of two: no thief exists. For 1, 2 and
  8 all blocked the changed then equal vectors give `Wait`, `Collect`
  (I/O only, if used and past baseline). Keep blocking work off the last
  worker. Deny the lookout CPU from 0 to 50 ms and even with a spare the
  first decision slips to 51. Reserve CPU headroom or isolate blocking
  work; a shorter timer cannot run during throttling.

## 3. A changing turn is not a stable backlog

Start with a sleeper. Before each sample the owner takes its only child,
which queues the next singleton. Three changed samples suffice to exceed
two without help. In 64 samples there are 64 retries and no finds through
73 ms. Freeze the turn and the next look helps at 74. This can keep the
clock fast forever **without a find**, but is not one child starving. In
`Shared::work` a singleton left behind another selected poll gets a
`Pile::behind` offer before that poll. A stable observed turn and available
child still suffice for help on the next comparison. If repeated backlog
itself should trigger help, try an offer on the second consecutive pending
observation per worker even if the turn changed. Check unnecessary calls;
merely suppressing retries would delay genuine stalls.

## 4. Rest and shutdown

Across 54 cuts (nine hold values, leave or stop before, between or after
two all-asleep looks), rest took 2, 11 or 20 virtual ms from a tick. Leave
requested notification exactly when resting, cleared quiet and disarmed
rest; stop won in every cut. No lost wake or endless idle polling appeared.
This tests gate states, not condition-variable delivery. The separate
`lookout_park` Loom and Shuttle tests exercise registration and faulty
variants; `counters` checks settled idle and the absence of sleeper patrols.

A find at 0 followed by two all-asleep looks at 1 and 2 clears the hold.
Wake at 3, no child at the 4 ms baseline, then a fresh stall just after 4:
retry at 14, help at 15. This is a first stall by design. If the series
must span rest, preserve the remaining hold until an absolute expiry on
rearm, **not** by waking an idle process periodically.

## 5. What the screen cannot tell us

The [probe](../perf/baseline/src/bin/probe.rs) sweeps the slow phase for
first stalls, but discards the seed for each group of eight and uses only
0–6 ms gaps for series. At 500 starts the modeled hold-8 p99s are 11 and
2 ms. Replace the gaps with 8–15 ms while keeping one owner active and
series p99 becomes 11; hold 16 gives 2. If both workers park for two ticks
and a child arrives immediately on rearm, even hold 2 gives 2 on the
original series (11 if continuously active). Add a separate active gap sweep
and count rest entries; do not silently change the running comparison.

Synthetic valid hosts with eight identical paired ratios each at 1.8, 1.9
and 8 give a passing median 1.9 despite the third host. The required range
exposes it; flag an individual breach for repeat before concluding. Four
11 ms waits among 500 otherwise 2 ms waits leave p99 at 2; five raise it
to 11. Keep p99.9 and breach counts. The native 20 ms service test also
accepts one success in five attempts, not a tail guarantee.

With no pending child, 5,000 singles/s still cost 100 active looks/s.
One and ten lasting finds/s including the seed cost 108 and 180.9. Rare
finds alone do not sustain fast mode. In contrast, pending work beside a
changed turn every tick gives 991 looks in the first second and 1,000/s
thereafter. Count retries separately from calls and timed wakes.

## 6. Short bursts: counts only

Seed a find, keep the 8 ms horizon, try one fresh stall at each integer
microsecond from 0 through 7,000. Count quiet looks and starts with two
observations within 1 ms. A 1 ms clock gives 8 looks and 0 such starts.
For just the first 2 ms, 500 µs gives 10 looks and 1,500 starts, 250 µs
14 and 1,750, 20 µs 106 and 1,980. The 500 µs burst covers all 1,000
starts in the first millisecond for two extra looks. Try it only if real
starts cluster there; it cannot fix the 8 ms cliff. A new find restarts the
burst, so repeated finds can cost 2,000 looks/s. No speed claim follows.
