# Who rings for a hundred sleepers?

**Keep `39c8cbef` without either change.** [One offer per recognized timer
batch](#paired-results) cut ARM futex calls 29% but not x86 calls, and lost
ARM p99 against the original moving base. Signalling after unlocking made
more futex calls on every host. Neither met the half-call target.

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

## Which wakes bought help?

[Run 53303791574](https://github.com/mkusaka/ritsu/actions/runs/53303791574),
`82d0e897`, Ubuntu 24.04, kernel `7.0.0-1020-azure`, 50 µs slack, strace
6.8, Rust 1.101.0. One Xeon, four EPYC, three Neoverse N2 and two V3.
CPUs 0–1 for the runtime, 2–3 disjoint. The following are **raw counts**
from five x86-64 / four ARM64 accepted attribution traces, not timing
comparisons. Each logged the unmodified rules with an instrumented build
of `39c8cbef`. Completions 848,915 / 704,289, minimum per task 1,632 /
1,745. All successful condition wakes matched returning waits by address
across each process. Wait entries within the markers need not match wake
entries: timeouts, changed words, unsuccessful wakes and window edges count.

| Object and rule | WAIT | WAKE | Woke someone | Empty episode |
| --- | ---: | ---: | ---: | ---: |
| Gate mutex | 17,748 / 21,999 | 34,994 / 43,630 | 818 / 618 | — |
| Timerfd mutex | 456 / 29 | 914 / 58 | 44 / 14 | — |
| FIFO mutex | 95 / 875 | 187 / 1,681 | 0 / 1 | — |
| Store mutex | 4 / 58 | 9 / 115 | 0 / 8 | — |
| Lookout condition | 37,604 / 44,326 | | | |
| Restore cover or wake from rest | | 17,652 / 21,732 | 7,855 / 12,334 | 3,770 / 6,349 |
| Shorten a committed wait | | 83 / 16 | 14 / 2 | 14 / 1 |
| Private worker condition | 23,175 / 31,381 | | | |
| First due wake into an empty queue | | 20,105 / 25,436 | 19,929 / 24,731 | 10,959 / 8,917 |
| Another due wake behind work | | 310 / 734 | 204 / 505 | 130 / 229 |
| Lookout distributing a detached task | | 2,439 / 5,199 | 2,104 / 4,607 | 35 / 44 |
| Lookout second ring after distribution (inferred) | | 1 / 1 | 0 / 0 | — |
| Lookout requesting event attendance | | 321 / 21 | 321 / 20 | 316 / 19 |
| Worker requesting attendance | | 0 / 6 | 0 / 0 | — |
| Spawn, forwarded, pre-poll, patrol, relief | | 0 / 0 | 0 / 0 | — |
| **Total** | **79,082 / 98,668** | **77,015 / 98,629** | **31,289 / 42,840** | **15,224 / 15,559** |

The two unlabelled private notifications were both by the lookout immediately
after a distribution to the same condition, within a due batch. `Shared::tell`
can ring for the destination, then call for surplus. The first ring consumes
the site tag. The second site is inferred; neither found a waiter. No task
in the steady fixture spawns or forwards. No inference about mixed workloads.

- **Locks** accounted for 36,104 / 45,484 WAKE calls. Only 818 / 618 gate
  unlocks woke a waiter. These maintain mutual exclusion and progress, not
  the 3 ms help path. Do not subtract them as redundant task calls.
- **Lookout** cover/shorten signals maintain deadline service if the worker
  leaves the event role then blocks. In 4,084 / 5,985 episodes the lookout
  detached timers. Even an empty return can install an earlier timeout;
  it is not evidence that the previous timeout sufficed. The lookout cannot
  poll the tasks it distributes. Of 316 / 19 apparently empty lookout calls
  for attendance, **313 / 19** led to an event wait. Keep both obligations.
- **Due offers** woke 20,133 / 25,236 workers. Of these, 11,089 / 9,146
  did no work before another wait (113 / 175 next waited for events). Of
  7,779 / 15,581 episodes with theft, every issuer got back to park. A
  further **1,643 / 8,343** wakes with work fit the conservative replay;
  **7,401 / 7,747** remain unresolved. No elapsed-time counterfactual was
  measured. Immediate help is still necessary before arbitrary callbacks or
  polls: the default adaptive lookout can be 10 ms from its next look.
  A cheap preceding poll is not a promise about the next one.

**Rejected trace.** ARM host 4 exited 1 (other nine jobs 0). One of 28,614
WAKEs was an unmapped address on the lookout thread, result zero. It was
not a registered worker or lookout condition. No speculative allocator
label. For audit only: WAKEs were gate 12,572, FIFO 454, store 12, timerfd
4, lookout cover 6,323 and shorten 1, first and later due 7,269 and 339,
lookout distribution 1,628 and attendance 11, unknown 1. There were 28,716
waits. Do not include these counts or impute a fifth host. No retries.

## Paired results

The ten hosts completed **all 900 independent rows**. 100 steady windows
advanced every task (8,530,285 / 8,874,589 sleeps, minima 1,615 / 1,729).
Below, x86-64 / ARM64 medians, CPU and p99 lateness in µs. Each contrast
is a median of paired host ratios, not a quotient of columns. `base` is the
original moving scheduler; `trial` is the accepted candidate base.

| Arm | Futex / 1,000 | CPU | p99 | Worst lateness | Serial calls (maximum) |
| --- | ---: | ---: | ---: | ---: | ---: |
| base | 196.5 / 278.9 | 1.307 / 1.997 | 49.37 / 27.48 | 750 / 672 | 9.566 / 9.088 |
| trial | 167.2 / 281.8 | 1.422 / 1.930 | 47.76 / 25.26 | 673 / 238 | 2.112 / 2.112 |
| batch | 166.3 / 205.1 | 1.278 / 1.769 | 45.16 / 28.24 | 2,316 / 536 | 2.110 / 2.110 |
| unlock | 252.9 / 305.1 | 1.721 / 1.882 | 44.27 / 24.69 | 770 / 357 | 2.120 / 2.110 |
| joint | 234.6 / 267.6 | 1.463 / 1.773 | 45.65 / 26.62 | 592 / 381 | 2.116 / 2.108 |

Each entry is **ratio (duplicate spread)**. Futex compares to `trial`;
CPU and p99 to `base`. The [reducer](../perf/sleep_offers_report.py) also
prints both comparisons for every metric.

| Arm | Futex x86 / ARM | CPU x86 / ARM | p99 x86 / ARM |
| --- | --- | --- | --- |
| trial | 1 / 1 | 1.088 (1.187) / .963 (1.045) | .956 (1.128) / .923 (1.045) |
| batch | 1.003 (1.042) / .710 (1.038) | .978 (1.187) / .872 (1.041) | .898 (1.128) / 1.028 (1.045) |
| unlock | 1.499 (1.022) / 1.090 (1.038) | 1.317 (1.213) / .942 (1.041) | .897 (1.128) / .971 (1.038) |
| joint | 1.443 (1.022) / .949 (1.057) | 1.012 (1.187) / .888 (1.041) | .914 (1.128) / .958 (1.038) |

**Reject both repairs.** No host halved calls with batching (ranges
.845–1.039 / .675–.738). Its ARM p99 excess against base was within
spread but missed the bar; against the candidate it was 1.063×, beyond
1.045. Unlocking first raised futex calls on all ten hosts. The joint arm
also missed x86 CPU, inside spread. These are whole-arm effects, not a
measurement of the individual locks in the changed builds. No new release
counters. This does not recover or erase the earlier serial tail outlier.

All 15 held shapes passed for all four candidate arms, **120,000** completed
observations, no loss. Maximum adjusted p99 across arms/hosts (µs):

| Held publication | Two CPUs | One CPU | Half quota |
| --- | ---: | ---: | ---: |
| Child with source | 2009 / 2004 | 1998 / 2003 | 1920 / 1917 |
| Bare child | 2003 / 2000 | 1990 / 1999 | 1835 / 1911 |
| Timer | 68 / 67 | 69 / 56 | 58 / 57 |
| Socket | 179 / 174 | 154 / 138 | 140 / 114 |
| Forward then block | 1848 / 1416 | 1940 / 1575 | 1987 / 1998 |

Raw p99 reached 51.678 / 51.720 ms; the adjusted test subtracts measured
throttling, not arbitrary descheduling. Require observed quota throttling.
Reproduce with `gh run download 53303791574 -p 'sleep-offers-*' -D results`
then `python3 perf/sleep_offers_report.py results`. The rejected trace is
retained; `python3 perf/sleep_wakes.py report results/sleep-offers-ubuntu-24.04-arm-4/wakes`
prints the audit breakdown and fails. The later burst-lane head `9881c4d6`
rejected its own FIFO/borrowed-waker package. No joint test of the branches.
