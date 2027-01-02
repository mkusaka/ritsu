# What holds up a precise timer?

**Use the [combined candidate base](#candidate-base-only), not a replacement.** Three former
burst crossings did not repeat, but the [written echo and depth limits](#burst-and-depth)
still fail. [Grouping costs more](#one-and-a-hundred) and worker affinity
trades ARM CPU for delay. Neither change is in the runtime.

## Candidate base only

The candidate-base decision supersedes the earlier self-wait rejection **only** for choosing
what to build on. Take `39c8cbef` as-is: shared timerfd, checked self wait,
singleton offers, active alarm coverage and bounded gated detach. [Serial
calls](#one-and-a-hundred) fell from 8.970 / 7.436 to 2.108 / 2.104 (limit
2.7), HTTP calls were 4.262 / 4.184 (6.8), worst adjusted held p99 was
2.007 / 2.003 ms (3). Still open: 1.152× x86 CPU at 100 and one x86 serial
p99 of 105.088 µs in 30 windows. The stricter experiment below still failed;
no reading, default, replacement limit or qualification result changes.

## Candidate 3 decision and burst merge plan

The integrator selected `39c8cbef` for the unfrozen candidate-3 base.
The earlier rejection below is the result against the trial's stricter
bars, not against the written 2.7-call sleep ceiling: the selected arm
used 2.108 / 2.104 calls per sleep vs 8.970 / 7.436, and serial CPU
was 0.336 / 0.302 of base. Open: x86-64 CPU at 100 sleepers was 1.152×
base; one of 30 serial p99 windows reached 105.088 µs. The later `a7f2c7c1` import adds evidence, tests and diagnostic tooling, not runtime code.

The current burst record at `9881c4d6` rejects the queue package against
both ARM64 controls; it is not a merge authorization. For a later
selected patch, start with the already merged sleep path:

| Shared cut | Integration and test |
| --- | --- |
| `task.rs` poll waker and `runtime/self_wait.rs` poll identity | If the borrowed-waker patch is selected, enter and leave `begin_poll` inside `poll_waker::with`, including unwinding, and keep the foreign-waker test; a token belongs to the actually polled task, not the registrar. Recheck the poll-waker and rights links, task Loom, and Miri under both borrow models. |
| `Shared::{schedule,work,steal,search}` and wake batching | Preserve timer-only deferral and immediate offers before foreign callbacks. Do not transplant a rejected reservation or batching rule, or suppress a singleton after a miss in the ready table. Recheck queue and duty links, post-nap patrol, the GenMC queue controls if a reservation changes, and the blocked-callback regression and its negative control. |
| `Driver::{alarm,collect_timers,cover_first}` and `Lookout::keep_watch` | Keep live-wait coverage and the 32-per-store gated drain. Neither a cached minimum nor a batch of socket notifications is a committed timer wait. Recheck timer-store and wait links, the 33-key Loom race, cancellation, late observation and held help under quota. |
| `scripts/duty-proof.py`, pilot workflows and ledgers | Retain distinct timing/count windows and exact receipts for both experiments; merge the link guards against the selected source, not by picking the newest file. Recalibrate both ARM64 controls and re-run serial and 100-sleeper cases before judging a combined build. |

## Alarm coverage

**The previous trial did not fix the audit finding.** At `0fe551e5` an
outside minimum called a worker, but a worker registering a foreign timer
could still mistake a remembered, cancelled minimum for a timed wait. In
[the flipped regression](../crates/ritsu-core-proto/tests/lookout.rs) from
`4eebd5f3`, the lookout is in a callback, both workers have parked, then
one registers a 20 ms alarm and blocks. With the stale deadline it got no
wake for one second (exit 101). With the repair a sleeper delivers the wake
both with and without that prior deadline. This is a test of service while
the callback is blocked, not a latency measurement.

`covers` accepts a committed event wait or a timed lookout wait that owns
an early enough deadline. `leave_wait` clears the latter before callbacks.
`follow` still remembers the next minimum, but remembering alone cannot
suppress attendance. [Loom](../crates/ritsu-core-proto/tests/lookout_park.rs)
races registration against returning to a timed wait under the gate. The old
predicate fails the call-or-wait assertion (101); the new one passes.

Limit each gated scan to **32 removals per store**, including rescue, sweep
and departure from the event wait. With two workers and an outside store
that is at most 96 removals per shared driver. A single global allowance
could repeatedly bypass another store. Republish the first remaining key
before unlocking and retain the use credit. After an alarm callback check
the regular patrol time before taking another batch. Normal delivery outside
the gate still drains all due entries. [The 33-tie schedule](../crates/ritsu-core-proto/tests/timers_loom.rs)
races a later insertion against the first cut and checks both minima and
final token release. The old tied-key control also ran outside a Loom model
when included by the integration binaries (101); run it inside Loom instead.

Reproduce each named test with `cargo +stable test --locked -p ritsu-core-proto
--features replacement-candidate --test BINARY NAME -- --exact`:

| Binary | Name | Exit after repair |
| --- | --- | ---: |
| `lookout` | `a_blocked_alarm_callback_still_lets_later_timers_call_a_sleeper` | 0 |
| `lookout_park` | `a_callback_is_not_a_wait_even_with_a_remembered_deadline` | 0 |
| `timers_loom` | `a_full_gate_batch_preserves_the_next_due_key_and_its_credit` | 0 |
| `timers_loom` | `a_tied_or_later_key_is_not_known_to_be_detached` | 0 |

These are bounded schedules and a native test. [The store contract](core-timers-proof.md#from-a-due-position-to-a-request)
does not prove driver progress, publication refinement, a time bound on lock
acquisition or allocation, or termination of user callbacks.

## Screen fixed before dispatch

Timerfd is the working clock. [Decision 0697](sleep-parts.md#ten-host-results)
(0501 at `0fe551e5`) still rejects that build. Compare against **both precision and cost**: Tokio batches
these 1 ms sleeps roughly **1.1 ms late** at small populations; low CPU per
sleep alone does not buy the same service. At 100, present Ritsu is the better
target: .708 / .670 µs CPU with 31 / 16 µs p99 lateness (x86-64 / ARM64).
See [the Linux, Tokio and Go paths](sleep-floor.md) and the [prior controls](sleep-parts.md#echo-attribution).

At most two free `prototype.yml` dispatches, `groups=[]`, `checks=false`,
`replacement_pilot=sleep-gate` then, only after that diagnosis, `sleep-store`.
Five GitHub Ubuntu 24.04 jobs per architecture, stable 1.101.0, two workers
and disjoint physical client CPUs. Use [the harness](../perf/sleep_gate.py)
with the [same slopes, steady windows and help fixtures](sleep-parts.md#rules-fixed-before-the-five-host-pilot).
Take within-host medians, divide within host, then take the five-host median.
Report maxima too. Require every pair; one retry only for invalid echo,
counted echo or depth windows. Log invalid attempts. Never repeat a valid
window. Do not use traced or instrumented samples for timing.

1. Echo first. Base `8e048a96`, previous `0fe551e5`, trial `5b101231`.
   On bursts compare `poll` (remove outside-poll singleton wake offers) and
   `quiet` (remove those in polls too). Both leave spawn and pre-turn offers
   alone. They are **negative controls**, not repairs: a forwarding callback
   may block. Predict fewer traced futex calls from `poll`; a further decrease
   with `quiet` implicates poll wakes. Use existing scheduler counters in a
   separate process. Repeat all four 5,000/s cells twice in reverse order for
   base and trial with present and Tokio timing controls. Check one-worker
   depths 83 and 125 twice with `depth_ok`. For causal evidence only use the
   [duplicate spread rule](sleep-parts.md#rules-fixed-before-the-five-host-pilot);
   an unreplicated crossing does not establish equivalence.
2. Then run three rounds at one and 100. `group` lets only the next blocking
   wait on the same worker group a still-future deadline up to **20 µs** after
   detaching a timer-only batch. No early fire, spin, change to the stored key
   or suppression of remote rearming. `local` uses existing `spawn_local` on
   the worker running each launcher; `both` combines them. This pins the task,
   **not** timer service, and cannot replace movable tasks that need help.
   Predict fewer timerfd arms from grouping and fewer peer wakes from affinity.
   Compare steady syscall categories and thread CPU/switch deltas in a separate
   1.8 s interior of a 2 s untraced window. Per-thread snapshots are not causal
   wake edges. Reject an improvement that costs precision.
3. Only then, at 10,000, collect three native and steady rounds and separate
   1,999 Hz software DWARF samples, 200 turns per task. Attribute insertion,
   removal and ARM outlined helpers by caller, not symbol name alone. Retain
   unresolved stacks and compare to disassembled direct branch sites. A static
   site is not a dynamic count, and samples do not price a replacement tree.

**Adoption is stricter.** No worse than base in each cell (cost and p99 ≤1,
rate ≥1; show worst lateness separately), serial p99 <30 µs, ≤2.7 calls per
1 ms sleep, ≤6.8 per HTTP request on the ported adapter, zero lost and every
adjusted held p99 ≤3 ms in all 15 shapes. Keep [the written gates](task-core-swap-checks.md):
echo CPU <1.03 against present and Tokio; depth CPU and p99 <1.03 and rate
> .98 against each. No relaxation of the other echo, depth, load or help
rules. Two processes and five hosts cannot qualify a replacement.

**Overlaps from the common moving base.** With `exp/tokio-burst-gap` at
`69101aef`: the `Shared::schedule` current borrow and pop/retirement in
`runtime.rs`, `scripts/duty-proof.py`, both pilot workflows and the idle note.
Its `task.rs` now borrows the poll waker. If combining, scope `begin_poll`
and its drop inside `poll_waker::with`, including unwinding; a table miss
must still offer. The combined path has not been tested.
The two branches now have the same `hostile_streams.rs` timeout repair and
constructor pairs in `scripts/similar.txt`; keep one copy.
With `exp/stage2-attribution` at `70ad4dfd`: `runtime/lookout.rs` (its test
module, our gated collection), `prototype.yml`, the timer proof page and
`perf/baseline.py` (its client PID trace hook). Its temporary external
`Spawner` placement and swap launcher in `probe.rs` were removed.
Both also touch atomic inventory, decisions, guide, principles and progress.
Preserve both sets of controls. Reuse `count_sample` / `scheduler_counts` and
`socket_calls.counts` as in the burst experiment, its disassembly check, and
stage 2's per-thread snapshot and software stack recording. No new runtime
counters or repeated serial role tracing.

## Burst and depth

[Run 53279594123](https://github.com/mkusaka/ritsu/actions/runs/53279594123)
at `063c0681`, all ten jobs exited 0. Host order: EPYC 7763, three 9V74,
7763; Neoverse V3, three N2, V3. Rust 1.101.0, kernel `7.0.0-1020-azure`,
50 µs slack, CPUs 0–1 vs 2–3. All **2,120 rows** are present. Of 280
traces, x86 host 1 trial single-1000 round 0 first checked 49,999 replies;
its one retry checked 50,000. No other retry. All 100 scheduler windows
checked 50,000 too. All 440 native echo windows passed `small_load_ok`;
one ARM host 4 `poll` burst-64 window had 50,010 replies, within the timing
rate rule (not a count window). All 160 depth windows passed `depth_ok`.

The old build's three misses against moving base **changed sign or fell
inside repeat spread**. Same previous scheduler on five more hosts per
architecture, not a pooled ten-host vote. Ratios below are host-paired;
`spread` includes the 1.01 floor. `poll/trial` and `quiet/poll` are the two
negative controls. Neither incremental contrast crossed in any burst cell.

| Old miss | Prior | Previous now [range] | Spread | Trial | Poll/trial | Quiet/poll |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| x86 B64 calls | 1.0191 | .9906 [.9830–1.0285] | 1.0320 | .9877 | .9949 | .9999 |
| ARM B64 CPU | 1.0314 | .9973 [.9880–1.0522] | 1.0307 | 1.0077 | .9892 | 1.0018 |
| ARM B1000 p99 | 1.0323 | 1.0102 [.9934–1.0472] | 1.0212 | 1.0041 | 1.0082 | .9939 |

At x86 B64 the trial now traded **−.115 futex for +.061 epoll waits** per
traced reply, opposite to the earlier +.201 / −.120. Untraced counter builds
made 203 / 205 / 205 / 204 scheduler calls per 1,000 replies for base,
trial, poll and quiet. Neither reversal establishes an offer repair. At
B1000 the previous build crossed on traced calls here (1.0161 / 1.0107),
not the trial. A new x86 S1000 trace miss (1.010835 vs 1.010000) was up
on five of five: +.048 calls including +.040 waits and +.014 writes, not
more futex calls. Component medians need not add. Keep forwarding help.

Trial/base **CPU · p99 · calls**; depth substitutes **rate** for calls.
Last columns give CPU vs present and Tokio separately; echo rates equal
base. The spread test is for explanation only, not the replacement gate.

| Cell | x86-64 | ARM64 | x86 vs present / Tokio | ARM vs present / Tokio |
| --- | --- | --- | --- | --- |
| Single 1000 | 1.0134 · 1.0377 · 1.0108 | 1.0016 · 1.0062 · 1.0083 | .9448 / 1.0071 | .9403 / 1.0255 |
| Single 64 | 1.0055 · .9030 · .9996 | 1.0033 · .9983 · 1.0003 | .9779 / .9976 | .9551 / 1.0154 |
| Burst 1000 | 1.0081 · 1.0030 · 1.0095 | .9970 · 1.0041 · 1.0098 | 1.0025 / 1.0087 | 1.1397 / 1.0509 |
| Burst 64 | 1.0135 · 1.0882 · .9877 | 1.0077 · 1.0220 · .9999 | 1.0338 / 1.0298 | 1.1406 / 1.0736 |
| Depth 83 | 1.0064 · 1.0253 · .9932 | .9846 · .9717 · 1.0154 | .9304 / .9986 | .9014 / 1.0514 |
| Depth 125 | 1.0032 · 1.0021 · .9969 | .9791 · .9629 · 1.0181 | .9251 / 1.0031 | .9076 / 1.0829 |

Depth vs Tokio also missed x86 p99 at 83 (1.0439) and ARM p99 and rate
at both depths (1.0807 / .9511 and 1.0678 / .9228). The ARM burst CPU
problem against present and Tokio is real in this screen even though the
old **increment over moving base** did not replicate.

## One and a hundred

x86-64 / ARM64. CPU, p99 lateness and maximum in µs. Serial CPU was
.939 / .870× Tokio, below it on every host. **One of 30 trial serial p99
windows exceeded 30 µs** (105.088, x86 host 3 round 1); no group window
did. Do not infer a hard bound from a median.

| Serial | CPU | p99 | Maximum | Calls |
| --- | ---: | ---: | ---: | ---: |
| Present | 9.28 / 3.31 | 18.39 / 10.39 | 145 / 128 | 2.104 / 2.102 |
| Tokio | 10.86 / 4.02 | 1084 / 1111 | 2130 / 2119 | 3.030 / 3.030 |
| Base | 29.92 / 11.60 | 21.09 / 11.08 | 179 / 353 | 8.970 / 7.436 |
| Trial | 10.05 / 3.50 | 21.23 / 10.70 | 1038 / 46 | 2.108 / 2.104 |
| Group | 9.88 / 3.57 | 19.26 / 10.59 | 1307 / 104 | 2.102 / 2.104 |

Serial trial/base p99 ratios .966 / .924. Trial calls peaked at 2.114
on both architectures. HTTP adapter calls were 4.262 / 4.184 (base
5.258 / 5.232, trial maxima 4.546 / 4.566). No loss in **30,000** held
observations. Worst adjusted p99 in ms for two CPUs, one CPU and half quota:
2.007 / 2.003, 1.988 / 2.001 and 1.977 / 1.987. Unadjusted half-quota
p99 reached 51.141 / 51.491. Actual throttling was required.

| 100 | CPU | p99 | Maximum | CPU/base | p99/base | Calls per 1,000 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Present | .579 / .665 | 27.83 / 14.87 | 1561 / 2349 | .461 / .324 | .601 / .522 | 41.1 / 44.6 |
| Tokio | .885 / 1.487 | 1174 / 1223 | 2263 / 1570 | .664 / .726 | 24.31 / 46.05 | 258.1 / 279.3 |
| Base | 1.273 / 2.047 | 48.05 / 26.55 | 558 / 335 | 1 / 1 | 1 / 1 | 259.7 / 395.7 |
| Trial | 1.375 / 1.909 | 48.34 / 27.00 | 1108 / 201 | 1.152 / .932 | .987 / .990 | 213.1 / 412.7 |
| Group | 1.783 / 2.420 | 49.75 / 27.62 | 513 / 994 | 1.432 / 1.134 | 1.00084 / 1.050 | 209.4 / 396.8 |
| Local | 1.362 / 1.688 | 49.78 / 34.39 | 806 / 489 | 1.094 / .806 | 1.028 / 1.220 | 234.5 / 255.7 |
| Both | 2.201 / 1.879 | 50.75 / 32.43 | 769 / 147 | 1.615 / .896 | 1.056 / 1.278 | 236.4 / 242.1 |

**Not one arm per deadline, nor one shared tree.** In 210 steady windows
(33,836,161 completions, minimum per task 775 / 846) the trial armed only
23 / 48 times per 1,000 sleeps vs present 20 / 22. But it made **162 / 281
futex calls** vs zero for present. Without tracing, the two workers and
lookout made 14,046 / 33,803 voluntary switches per 1.8 s vs 3,733 / 3,811
for the present process. Both workers ran (91 and 91 / 149 and 145 CPU ms),
and the lookout used 32 / 35 ms. This implicates sharing and attendance,
not proof that two workers wake for each expiry. The timer trees are already
per registering worker plus an outside store; the reader scans all of them.

Grouping reduced arms only to 23 / 46 and increased CPU on all ten hosts
(1.258 / 1.203× trial). It increased voluntary switches to 15,930 / 51,420.
Affinity brought ARM futex calls down to 185 and CPU to .884× trial on five
of five, but lost p99 against base on all five. x86 CPU was mixed. Pinning
also changes queue and task representation; no isolated cost per migration.
Both together missed p99 on both architectures. Reject both approaches.

## Ten thousand and the timer stores

[Second and final pilot](https://github.com/mkusaka/ritsu/actions/runs/53285148498),
same `063c0681` revision, Rust and slack. x86 hosts 1, 2 and 5 were Xeon
6975P-C, kernel `7.0.0-1018-aws`, CPUs 0,2 vs 1,3. Hosts 3 and 4 were Xeon
8573C and EPYC 9V74. ARM was V3, N2, V3, N2, V3. The latter seven had the
first run's kernel and CPU placement. All **120 timing and 120 steady**
windows completed, with 631,284,617 steady completions (least 258 / 252).
Do not use a comparison between different host pools to price a change.

| 10,000 | CPU µs | p99 µs | Maximum µs | Calls per 1,000 |
| --- | ---: | ---: | ---: | ---: |
| Present | .620 / .522 | 2189 / 2973 | 6838 / 8278 | .023 / .024 |
| Tokio | .591 / 1.279 | 3354 / 6985 | 5836 / 8030 | 1.590 / 1.027 |
| Base | .781 / 1.107 | 5080 / 9317 | 14416 / 20897 | 8.445 / 4.517 |
| Trial | .770 / 1.045 | 5006 / 8503 | 17573 / 17339 | 5.517 / 3.955 |

Trial/base CPU .980 / .919, p99 .902 / .933, calls .672 / .888. This
still cost **1.241 / 1.917× present CPU** and the x86 maximum rose.

**Insertion cost remains unknown.** All five x86 jobs exited 0, but the
trial's 45,556 software samples included 33,383 empty stacks (base
35,230 of 46,934). Only 69 / 52 trial/base stacks identified timer code
or its `(Instant, u64)` key; 26 / 26 included B-tree insertion and 9 / 15
showed removal. Too few and too selectively resolved to estimate percentages
or separate the lock from insertion. Do not treat empty samples as cheap
operations. The [previous PC evidence](sleep-parts.md#concurrent-counts-and-cost)
identifies insertion as a candidate, not its removable cost.

**ARM sites, not dynamic attribution.** All five ARM jobs exited 1: all 30
`perf record` attempts exited 255, reporting that `cpu-clock:uH` lacked
sampling/overflow interrupts. No substitution or third pilot. All ten
`objdump` + `addr2line -i` lists succeeded. Direct calls or tail branches
with a timer source frame were identical in count on each host:

| Helper | Base sites | Trial sites | Inlined callers |
| --- | ---: | ---: | --- |
| `__aarch64_cas4_acq` | 6 | 7 | Store mutex acquisition including add, take, renew and cancel |
| `__aarch64_swp4_rel` | 7 | 8 | Store mutex release, including alternative returns |
| `__aarch64_ldadd8_acq_rel` | 2 | 3 | First-use increment and last-use decrement through duty marks |

The two take paths account for separate sites. These are not atomic
operations per entry. There is no evidence here that tree comparison uses
an outlined helper or that these sites explain most of the earlier ARM PCs.

**Design note, not an implementation.** Keep the existing per-worker trees
and external store. The untested change would be exclusive *service* by the
registering worker, not just sharding the keys. Keep cancellation by original
store and serial even after migration. Under the store lock publish the first
key and transfer its single duty credit exactly as today. A remote earlier
minimum must still shorten or interrupt a committed wait. Before an owner
blocks or runs a callback, the shared rescue path must be able to claim a
bounded prefix, republish the remainder and give back the credit exactly once.
A mailbox that only the blocked owner can drain fails the first regression.
First measure insert vs lock time with matching deadlines and a verified
sampling denominator. No tree replacement or private ownership on this data.

## Reproduction and disposition

```sh
gh run download 53279594123 -p 'sleep-gate-*' -D results
gh run download 53285148498 -p 'sleep-store-*' -D results
python3 perf/sleep_gate_report.py results
```

**No replacement.** Preserve the safety changes for review separately
from this failed screen. Neither the timing arms nor the two unsafe negative
controls change the default. No third pilot, paid run or freeze.
