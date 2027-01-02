# Who rings for a hundred sleepers?

Start at [the shared candidate base](sleep-gate.md#candidate-base-only),
`39c8cbef`. Its 162 / 281 futex calls per 1,000 sleeps are not necessarily
worker wakes. Predict that offers after a batch and reattending the next
alarm dominate, not the cost of switching the tree minimum. Tokio 1.55.0
can delay notification until the driver returns (see the [scheduler
comparison](https://github.com/mkusaka/ritsu/blob/81d7255a2ea692273083f9a819bd76f8f805cf2d4335d8c7ee0558d3feb0b12c/docs/tokio-burst-gap.md#follow-one-reply)); a Ritsu callback may
forward one wake and block forever. Do not borrow a queue, waker or FIFO
change from `exp/tokio-burst-gap` at `81d7255a`. That head also limits
retry to one waiting peer. Our disposable edits touch only offer dispatch
in `Shared::schedule`, the timer delivery guard and lookout notification;
no speculative queue or poll-reference changes.

## Counts before timing

On Linux, extract `sleepers` from the probe, 100 movable Send tasks, default
1 ms watch, two workers. After all tasks complete five sleeps use the same
steady markers and require every task to advance. No CPU, latency samples or
per-event clock reads. In a disposable copy log private and lookout condition
calls, work stolen, alarms detached, polls and park attempts. Join each
notification to the actual strace futex entry and result by thread, address
and ordinal across the **whole process**, then select entries between markers.
Reject missing events. Count waits separately. A return of zero from WAKE
is not a woken worker. A mutex unlock does not request help. For a successful
condition notification follow the awakened thread to its next block. Count
work found separately from work that required another worker. A subsequent
sleep by the issuer is evidence of progress, not a wall-clock bound.

For this closed population there is no user code between the direct wakes,
no spawn, forwarded wake or blocking poll in steady state. Compare the total
polls to drain the issuer plus stolen prefix to **22 turns** (100 µs per
turn, leaving 800 µs of the 3 ms budget for everything else, as in the
[help assumptions](sleep-parts.md#who-owes-help)). This is a conservative
conditional replay, not an observation of a counterfactual. Larger prefixes,
alarm roles and missing boundaries cannot certify dispensability. Keep all
unknowns. If the calls are required stop; otherwise document the breaking
schedules before trying at most two local rule changes.

To reproduce from the worktree on Linux (select two allowed CPUs):

```sh
mkdir -p target/wakes target/trace
git archive 39c8cbef Cargo.toml Cargo.lock crates perf/h2-server | tar -x -C target/wakes
python3 perf/sleep_wakes.py target/wakes
(cd target/wakes && cargo +1.101.0 build --release --locked -p ritsu-core-proto --features replacement-candidate --bin wakes)
(cd target/trace && taskset -c 0,1 strace -f -qq -e trace=futex,write -o trace ../wakes/target/release/wakes)
python3 perf/sleep_wakes.py report target/trace
```

The [logger](../perf/sleep_wakes.py) assumes the Linux standard library's
futex layouts. Condition addresses must match exactly. Each condition has
one possible waiter; the next recorded return under its lock follows a
successful notification. Reject reuse of one return for two hits. Logging,
strace and machine placement can perturb contention and batch sizes.

## First attribution and breaking schedules

One ARM64 Linux guest, stable 1.101.0, `strace -f -qq -e trace=futex,write`
only. Of 55,067 completions (minimum 534 per task), 6,112 futex entries
were **3,094 waits and 3,018 wakes**. This is not the historical host or
an estimate of native frequencies. All wakes reconciled. A hit means the
kernel woke a waiter, not that a task ran. Empty means no poll, expiry or
worker call before blocking again; a waiter can still have taken a role.

| Issuer and rule | WAKE | Hit | Empty | Polled or detached | Fits replay |
| --- | ---: | ---: | ---: | ---: | ---: |
| Worker, first due into empty FIFO | 558 | 544 | 51 | 493 | 67 |
| Worker, another due behind work | 31 | 28 | 5 | 23 | 13 |
| Lookout, distributed expiry | 354 | 336 | 5 | 331 | — |
| Lookout, ask for alarm attendance | 2 | 2 | 1 | 1 | — |
| Worker, restore lookout cover | 542 | 376 | 110 | 266 | — |
| Worker, shorten lookout wait | 104 | 37 | 35 | 2 | — |
| Unlock park gate / timerfd / FIFO / store | 1259 / 164 / 2 / 2 | 357 / 18 / 0 / 0 | — | — | — |

No steady forwarded wake, spawn, pre-poll call or patrol signal hit a
private condition. All 460 episodes with theft after a due offer had an
issuer that got back to park; **80** fit even charging the entire stolen
prefix and all issuer polls. Of the 572 workers woken by due offers, 56
found nothing and the other 436 are unresolved under this test. Neither a
short episode nor a zero-result WAKE permits ignoring the sleeper-bit race.
The lookout cannot poll movable tasks, and a worker cannot promise the
next deadline across a user poll. Keep those calls. Mutex handoff is not a
help rule. This points to two narrower trials, not to silencing a worker
because its previous poll was short.

1. **Batch.** A wakes a runnable, the next user callback blocks, B checked
   empty and sleeps. A last-only offer strands the runnable. Conversely if
   A offers only the first item, B can drain it, withdraw and park before A
   adds the rest. Try one final offer on a **timer-only** batch of 2–32
   recognized runtime wakers, before any poll. Reject the whole shortcut
   on any unknown waker or nested poll; keep ordinary offers for them,
   spawns and every pre-poll remainder. The runtime-waker classification
   and bounded return of those callbacks are assumptions, not Verus facts.
   Predict fewer private calls and fewer repeated offers, not one wake saved
   per timer: there were only 31 later-item wake syscalls.
2. **Unlock.** Waking before publishing the shortened deadline lets a
   lookout see the old deadline and sleep through the change. Unlocking and
   then rechecking whether a signal is owed can lose the signal when a
   second publisher sees the new promise. Capture the obligation under the
   gate, then notify immediately **after** unlocking, without intervening
   callbacks or another check. Keep worker attendance and all rest/stop
   obligations. Predict less contention on the gate, not fewer deadlines.

## Screen fixed before measuring

Run `prototype.yml` with `replacement_pilot=sleep-offers`, `groups=[]`,
`checks=false`. The [generator](../perf/sleep_offers.py) repeats the
count-only trace on each host first, then builds uninstrumented `base`
(`8e048a96`), `trial` (`39c8cbef`), `batch`, `unlock`, and `joint` (both).
Reject an unreconciled trace, retain independent timing samples. Test all
four candidate configurations once per held shape with 200 observations;
the duplicates below are for the 100-sleeper and serial call comparisons.
One free GitHub screen: five ubuntu-24.04 and five ubuntu-24.04-arm hosts,
Rust 1.101.0, disjoint placement. Keep `39c8cbef` as control, also compare
CPU and p99 against the original moving base. Two fresh processes in reversed
order per host and arm, original [sleep and steady methods](sleep-parts.md#rules-fixed-before-the-five-host-pilot).
Use the within-host mean, divide within host, then report median across five;
compare each excess to the larger of 1.01 and each arm's median high/low
ratio. Spread does not turn a missed bar into a pass. Require at most half
the candidate's futex entries per 1,000 completions, CPU and p99 at 100 no
higher than base on either architecture, every serial count ≤2.7, all 15
adjusted held p99s ≤3 ms with no loss, actual throttling for half quota,
Loom and Verus including fault controls. No missing pairs, retries of valid
windows, timing from logging builds, deadline grouping or worker pinning.
No change to any replacement limit.

`call_loom::last_batch_offer` races repark with the last offer after a
withdrawal. The first harness failed (exit 101): Loom 0.7.3 treats ordinary
SC accesses as AcqRel (see its README, limitations). Explicit **model-only**
SC fences represent the two SC store-to-load edges. No production ordering
changed. `lookout_park::signal_after_unlock` races two publishers with a
committed long wait. Both tests reject the planted omissions. The usual
Verus `watch` proof and `duty-proof` mutations still check the unmodified
sleep/offer machinery. Neither verifies the generated code, wake identity,
scheduling progress or real latency.
