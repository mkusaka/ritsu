# What pays for a shared sleep?

**Keep one timerfd arm for the experiment. Do not adopt the combination.**
It recovered the serial and 100-sleeper p99, not a hard 100 µs bound.
The [ten-host results](#ten-host-results) still miss concurrent CPU and
burst echo. Neither the timerfd arm nor the old in-poll offer alone
explains a repeatable 1% CPU loss on single arrivals.

## Rules fixed before the five-host pilot

The [first trial](sleep-floor.md#six-host-results) beat Tokio at one
outstanding timer but missed concurrent CPU, lateness and echo. Do not
adopt it. Keep all replacement limits against present and Tokio unchanged.
This screen only compares parts against the moving base. No freeze.

Run `prototype.yml` with `replacement_pilot=sleep-parts`, `groups=[]`,
`checks=false` on five free Ubuntu 24.04 hosts each of x86-64 and ARM64,
Rust 1.101.0, two workers on two logical CPUs with separate physical CPUs
for load generation. [The harness](../perf/sleep_parts.py) builds each arm
at the same path. All use the merge at `63f28e54` including the new public
join key; the following substitutions affect only disposable builds.

| Arm | What changes | Contrast |
| --- | --- | --- |
| `base` | Shared scheduler at `8e048a96` | Control |
| `mark` | Record the current task waker as at `4dccfc00` | Poll bookkeeping alone |
| `offer` | Mark plus the old singleton offer inside a poll | Offer alone vs base; incremental vs mark |
| `wait` | Mark plus deferral to checked park, timerfd | Self wait alone vs base; incremental vs mark |
| `pair` | Both, timerfd | Interaction; compare to wait and offer |
| `api` | Pair but require `epoll_pwait2`, still arm timerfd | Change the syscall even for echo |
| `old` | Original combination at `4dccfc00` | Fold short deadline into timeout vs api |
| `trial` | Repaired protocol below, timerfd | Portable candidate |
| `direct` | Repaired protocol, short timeout as in old | Clock choice on the same protocol |
| `rescan`, `relock` | Trial restoring unconditional later-registration cover or locked cancellation respectively | Cost of each local repair at 100 and 10,000 |

**Echo.** At 5,000/s, single and burst with 64 and 1,000 connections, run
all arms through `direct` twice each in reverse orders, 10 s per process,
500 ms warm-up for timing, `small_load_ok`. Separate strace runs, 50,000
checked replies. Retry an invalid echo window once, record every rejection;
never rerun a valid window. Missing pairs mean no verdict. For each metric
(calls, CPU, p99) divide the two-run trial mean by the two-run base mean on
each host, then take the median across five. Compute the high/low duplicate
ratio on each host for each arm. **Worse** means strictly above the largest
of 1.01 and the two arms' median duplicate ratios. Do not pool spreads across
cells, architectures or metrics. Report all ratios, not just misses. A small
excess not distinguishable from duplicate spread does not identify a cause.
Predict the old waker clone costs CPU even on polls without timers; the
choice of timeout itself should not add a call to timer-free echo.

**Sleep.** Three rounds, host medians first. Repeat the first pilot's untraced
CPU slopes (500→3,000 serial, 50→500 and 10→60 per concurrent task) and
p99 and worst lateness (1,000 serial observations; long concurrent series).
The CPU includes the population harness in concurrent cells. Compare serial
CPU to Tokio and counts to 2.7. Compare p99 to the base and 100 µs, reporting
maxima even if p99 passes. Prefer timerfd if it restores latency within the
serial CPU and count limits. An unsupported syscall cannot be the only path.
Repeat the separate 500→1,000 strace slopes for serial sleep and the
`43cf6c08` HTTP/1.1 adapter rehearsal (≤6.8 calls/request).

**Steady counts.** No difference of whole processes. In a separate process
have all tasks complete at least five sleeps, then count syscall entries
between two stdout marker writes over two seconds. Exclude both markers and
resumed halves, include the coordinator's sleep. Divide by the change in
per-task completion counters across the markers. Require every task to
advance. This counts traced work, not an estimate of native CPU. Per-task
snapshot reads and write interception can skew the edges; retain the totals
and smallest per-task delta. Never replace a failed window with zero.

**Attribution.** In separate builds with line tables, link the [PC sampler](../perf/sleep_profile.c)
into the moving probes. Sample `sleep-10000` for 200 turns per task, three
times. Use the innermost identifiable inline frame to separate tree work
(add, detach, cancel), deadline scans and attendance, scheduling queues,
wake/dispatch and other or unresolved PCs. Compare the two one-change
reversals against the plain trial, not against sampled timing. Expect scans
and cancelling already detached entries to cost more when stores are busy.
A sampled PC is not an elapsed-time charge: the histogram excludes shared
libraries, has finite resolution and can lose racing increments. No inference
about kernel stacks, and no change to the timer structure on this evidence.

## Who owes help

The [schedule model](../scripts/models/self_wait.py) precedes the repair.
A clock read every 32 turns can miss even the first 3 ms at 100 µs per
turn. Read each shared candidate turn, including with no source. For two
workers, if a computing peer just missed the publication, the first patrol
records the turn, the next steals on the unchanged turn. At most two
1 ms intervals plus two 100 µs boundaries leave 800 µs for dispatch,
visibility, queueing and other overhead. A sleeping peer must see the offer
on recheck or be called; a search in progress owes completion. A worker must
offer any remaining movable work *before* polling something that may block.
There is no finite wall bound with arbitrary OS starvation, blocking locks,
a backlog of arbitrary polls or no eligible worker. A free worker here has
the CPU and bounded turns to service the offer, not just a thread ID.
This assumes the default watch, a visible stable victim turn on both looks
and one eligible task without intervening user code. With more workers a
changing earlier peer can stop this scan before the victim. There is no
finite bound from the two-look argument then. The old bare budget alone
was up to 2 × (1 + 3.2) ms; with the wrong silent callback and no lookout,
the delay could be the whole block, even forever.

A foreign callback can wake just one task and then wait for it. Offer even
one movable publication, including a local spawn outside a poll. The only
exception for local delivery is a sole callback with the same vtable as an
actual runtime task waker and the same data address as the runnable it
scheduled. The cache is a hint: a different vtable forces an offer. A
multi-callback batch cannot use this exception. Compare addresses only;
the poll owns its waker, and no pointer is dereferenced. As with `will_wake`,
self deferral requires both identities during an active poll. A guard clears
poll state on unwind. The tests for a bare clock budget and one forwarded
wake without the lookout both failed on the previous code (exit 101).

An outside registrar cannot wait on its next turn. For a new minimum it
requests an event worker even if the lookout already has an early enough
clock, then records independent coverage. The existing two-task blocking
callback test twice caught delivery on the lookout without this rule.

Only the registering worker can defer a minimum of its own store. A later
foreign registration there still needs cover in that turn; outside it the
previous turn already transferred cover. Renewal still covers independently.
Skip locking to cancel only when the published minimum is **strictly later**
than the key: that key cannot be live. Encoded ties, including saturation, use
the locked path. This assumes the existing store publication order, not a
new proof of its memory model. Test equal deadlines and the last use credit.

Test 200 blocks per shape on two CPUs, one CPU and half quota (50/100 ms on
one CPU, require actual throttling). In addition to the original child,
socket and timer fixtures, remove the far timer for a bare child and time
resumption after a callback forwards one wake then blocks for 50 ms. Require
zero loss and **every** held p99 ≤3 ms after subtracting only observed
throttling. Keep unadjusted values. Tests and a bounded model are not proofs.

## Pilot log

The first [dispatch](https://github.com/mkusaka/ritsu/actions/runs/53259751497)
at `35311290` could not link the ARM64 profile probe. The sampler object came
after libc, so the link missed the stack guard. Repeat the libc linker script
after that object without disabling stack protection. Retry only ARM64 with
`runner=github-arm64`; do not rerun valid x86-64 measurements. No change to
any timed executable or the count method.

**Overlap with `exp/tokio-burst-gap` at `a74f9ceb`:** `runtime.rs`
(`Shared::schedule` takes a borrowed current there; keep the singleton
check here, and preserve retirement when skipping a speculative pop),
`scripts/duty-proof.py` (separate controls), `prototype.yml` and
`replacement-pilot.yml`, the atomic inventory, decisions, guide, principles
and progress. No change here to task transitions, queue internals,
readiness, locks or atomic orderings. The only `task.rs` hooks are poll
identity and a runnable's waker address. Timer changes are in `driver.rs`,
`timers.rs` and `runtime/self_wait.rs`.

## Ten-host results

**Receipt.** Use the five x86-64 results of the first dispatch and the five
[ARM64 results](https://github.com/mkusaka/ritsu/actions/runs/53264424632)
at `a7f9cd76`. In host order: EPYC 9V45, 7763, Xeon 6973P-C, 9V45, 7763;
Neoverse V3, N2, V3, N2, N2. All reported Rust 1.101.0, kernel
`7.0.0-1020-azure`, 50 µs slack, CPUs 0–1 versus 2–3 and passed the physical
separation check. No old kernel was run. The opt-in candidate no longer
enables `rustix/linux_5_11`; its traces used `epoll_pwait`, not `epoll_pwait2`.
The later merge of `d792c9bf` did not change this prototype. Reproduce from
separate artifact directories, keeping the successful ARM builds only:

```sh
gh run download 53259751497 -p 'sleep-parts-ubuntu-24.04-[1-5]' -D results
gh run download 53264424632 -p 'sleep-parts-ubuntu-24.04-arm-*' -D results
python3 perf/sleep_parts_report.py results
```

The [reducer](../perf/sleep_parts_report.py) prints each echo ratio and its
threshold, incremental contrasts and PC buckets. For sleep use `parts.jsonl`,
median of the three rounds within each `(cell, tool, arm)` on each host, then
median across hosts. Pair before dividing or subtracting. Worst means the
maximum over all rounds. Below, **x86-64 / ARM64**, CPU and lateness in µs.

### Clock choice

| Arm | Serial CPU | Calls | Serial p99 | Serial worst | 100 CPU | 100 p99 | 100 worst |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Present | 8.35 / 3.41 | 2.104 / 2.102 | 22.0 / 11.3 | 471 / 547 | .708 / .670 | 31.4 / 16.2 | 1,022 / 389 |
| Tokio | 9.60 / 4.18 | 3.028 / 3.032 | 1,126 / 1,111 | 1,504 / 1,164 | .742 / 1.459 | 1,183 / 1,210 | 1,485 / 1,427 |
| Base | 22.21 / 11.44 | 8.126 / 7.422 | 25.9 / 12.1 | 362 / 565 | 1.172 / 2.070 | 50.9 / 27.7 | 427 / 256 |
| Old direct | 7.94 / 3.49 | 1.116 / 1.114 | 69.9 / 59.9 | 315 / 173 | .840 / 1.302 | 108.0 / 105.4 | 1,976 / 841 |
| Old pair, timerfd | 8.57 / 3.61 | 2.106 / 2.104 | 21.6 / 9.9 | 229 / 1,322 | 1.235 / 2.288 | 55.4 / 27.5 | 508 / 160 |
| Repaired direct | 7.83 / 3.49 | 1.118 / 1.112 | 73.0 / 59.1 | 868 / 540 | .779 / 1.132 | 106.3 / 99.6 | 855 / 1,124 |
| **Trial, timerfd** | **8.41 / 3.52** | **2.106 / 2.108** | **23.4 / 10.6** | 523 / 102 | 1.238 / 1.922 | **54.3 / 24.8** | 564 / 649 |

One arm plus one wait and .106 / .108 futex calls. Against repaired direct,
timerfd cost +.920 / +.128 CPU per serial sleep (paired +9.9% / +3.8%),
cutting p99 by 49.6 / 48.6. Trial CPU / Tokio was .965 [.837–1.002] /
.871 [.635–.928]; x86 host 4 missed by .17%. Direct was .877 / .841.
Trial p99 stayed below 100 in all 30 serial and all 30 hundred-sleeper
windows. The maxima did not: 4 / 2 and 11 / 13 windows respectively.
At 100, direct missed p99 in 9 / 7 windows and trial p99 was still
1.042 / .941× base. Tighter timing was expensive: trial CPU at 100 was
1.684 / 1.758× direct and **1.692 / 1.317× Tokio**. HTTP calls/request
were 5.284 / 5.236 base, 4.292 / 4.258 direct and **4.294 / 4.210 trial**
(worst 4.492 / 4.558). These are ported adapter counts, not HTTP timings.

### Concurrent counts and cost

All **300** steady windows completed. Across all arms 774,248,880 sleeps
and 8,207,503 syscall entries; the least progress by one task in any window
was 274 / 252. Counts below are per **1,000** sleeps to keep the smallest
positive value visible. No release-wave subtraction.

| Arm | Calls at 100 | Calls at 10,000 | CPU/sleep at 10,000 | p99 at 10,000 | Worst at 10,000 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Present | 41.08 / 48.49 | .0208 / .0207 | .641 / .628 | 2,304 / 3,551 | 4,288 / 9,367 |
| Tokio | 277.99 / 274.70 | 1.326 / 1.294 | .510 / 1.260 | 2,656 / 6,798 | 6,104 / 8,430 |
| Base | 305.44 / 404.24 | 9.219 / 4.466 | .808 / 1.130 | 5,165 / 9,403 | 11,878 / 18,541 |
| Old direct | — | — | .838 / 1.285 | 5,966 / 10,403 | 13,490 / 21,997 |
| Repaired direct | 196.79 / 301.11 | 7.517 / 4.326 | .741 / 1.066 | 5,113 / 8,713 | 14,874 / 21,078 |
| **Trial** | **354.66 / 429.46** | **7.472 / 4.294** | **.784 / 1.059** | **5,166 / 8,290** | **11,977 / 20,145** |

At 10,000 the trial cost .967 / .925× base, **1.390 [1.242–1.710] /
.836 [.786–.865]× Tokio**. All p99s missed 100 µs. Changing the serial clock cannot
solve a backlog this large: 10,000 completions at the measured CPU would
consume about 3.9 / 5.3 ms even split evenly on two CPUs. This is a demand
estimate for a wave, not a lower bound on each task's lateness.

Median host share (%) of executable PCs, pooling three profiles **within**
each host. `Store` includes tree operations, key comparisons, locking and
publication. `Task` includes wake and dispatch; `queue` includes scheduling
and queue locks. Outlined atomic helpers are split out of the residual; no
caller can be recovered from their PCs alone. Shares need not sum to 100.

| Arm | PCs | Store | Scan | Attendance | Queue | Task | Probe | Outlined | Other |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Base | 1,611 / 2,727 | 36.7 / 12.2 | .8 / .6 | 2.6 / 1.2 | 7.7 / 1.0 | 14.7 / 2.7 | 6.9 / 3.3 | 0 / 65.5 | 32.0 / 11.2 |
| Old | 1,693 / 3,102 | 32.3 / 13.4 | 1.1 / 2.2 | 6.2 / 1.4 | 8.7 / .8 | 14.2 / 2.2 | 5.0 / 3.2 | 0 / 65.5 | 31.0 / 9.7 |
| Trial | 1,491 / 2,468 | 31.9 / 14.9 | .9 / .2 | 3.1 / 2.6 | 10.9 / 1.4 | 12.8 / 3.1 | 6.7 / 2.6 | 0 / 60.0 | 34.1 / 11.1 |

Of the trial store PCs, 339 / 213 identified insertion, 29 / 28 detachment,
25 / 85 cancellation and 68 / 52 no specific operation. The tree is the
largest named x86 bucket, not a measurement of what a wheel would save.
The ARM64 concentration in helper symbols does not identify the caller or
price an atomic. There is no paired Tokio stack profile.

- Restoring the cancellation lock cost **1.066 / 1.107×** trial CPU at
  10,000, worse on every host. Restoring unconditional scans cost **.986 /
  1.084×**, cheaper on every x86 host and dearer on every ARM host. The
  latter reversal includes removing the current-turn lookup. At 100 the
  corresponding ratios were 1.038 / 1.081 and 1.030 / 1.115, with mixed x86
  signs. Keep the strict cancellation check as the stronger local result;
  conditional scans are not a portable win.
- Reversals are not additive. Do not change the tree, queue or wake path on
  these samples. Next isolate insertion cost with the same deadlines and
  visibility rules, and measure which atomic helpers the store actually calls.

### Echo attribution

Median host ratios against base, **CPU · p99 · traced calls**. `!` exceeds
both 1.01 and duplicate spread before rounding; `—` lacks a complete pair.
S and B are single and burst; the number is the connection count.

| x86-64 | S1000 | S64 | B1000 | B64 |
| --- | --- | --- | --- | --- |
| Mark | 1.003 · 1.010 · 1.000 | 1.006 · .984 · 1.000 | 1.007 · .973 · 1.000 | .993 · .952 · 1.003 |
| Offer | 1.015 · 1.049 · — | 1.013 · 1.083 · 1.000 | .996 · 1.008 · 1.009 | .995 · .963 · 1.013! |
| Wait | 1.004 · 1.075! · .999 | 1.011 · .949 · 1.000 | 1.012! · 1.011 · .999 | 1.009 · .996 · .999 |
| Pair | 1.040! · 1.157 · — | 1.003 · .960 · 1.000 | 1.008 · 1.013 · 1.015! | 1.008 · .974 · 1.034! |
| API | 1.005 · 1.044 · — | 1.002 · 1.093 · — | 1.022! · 1.043! · 1.011! | 1.007 · .941 · 1.020! |
| Old | 1.014 · .999 · — | .994 · 1.025 · — | 1.004 · 1.002 · 1.010! | 1.006 · .955 · 1.020! |
| **Trial** | 1.009 · 1.019 · — | .974 · .965 · 1.000 | .996 · 1.002 · 1.003 | 1.005 · 1.004 · 1.019! |
| Direct | 1.016 · 1.062! · — | 1.001 · .967 · 1.000 | 1.005 · 1.004 · 1.008 | 1.010 · 1.005 · 1.008 |

| ARM64 | S1000 | S64 | B1000 | B64 |
| --- | --- | --- | --- | --- |
| Mark | 1.011 · .989 · 1.000 | 1.015 · 1.013 · 1.000 | .995 · .995 · .999 | 1.009 · 1.007 · 1.000 |
| Offer | 1.005 · .992 · 1.007 | 1.003 · 1.003 · 1.000 | 1.015! · .994 · 1.007 | 1.024! · 1.059! · 1.000 |
| Wait | 1.001 · .989 · 1.000 | 1.022! · 1.002 · 1.000 | 1.011 · 1.006 · .999 | .998 · .988 · 1.001 |
| Pair | .990 · .977 · 1.008 | 1.005 · 1.006 · 1.000 | .994 · 1.066 · 1.007 | 1.015 · 1.021 · 1.000 |
| API | .996 · 1.020 · 1.007 | 1.009 · 1.022 · 1.000 | .992 · .992 · 1.007 | 1.014 · 1.056 · .999 |
| Old | 1.025 · 1.038! · 1.008 | 1.019 · 1.010 · 1.000 | .993 · 1.014 · 1.007 | 1.028 · 1.041 · 1.000 |
| **Trial** | 1.004 · 1.035 · 1.008 | 1.013 · 1.013 · 1.000 | 1.010 · 1.032! · 1.008 | 1.031! · 1.031 · 1.000 |
| Direct | 1.003 · 1.003 · 1.008 | 1.018! · 1.013 · 1.000 | .998 · 1.036! · 1.008 | 1.008 · 1.012 · 1.000 |

**Where did the 1% go?** In this pilot the original combined S64 CPU ratio was .994 /
1.019, below 1.019 / 1.021 duplicate thresholds. Mark alone did not cross.
Wait alone crossed on ARM S64, but wait/mark was 1.008 / 1.008, offer/mark
1.004 / .989, API/pair .999 / 1.011 and old/API 1.001 / .997. None of those
incremental CPU contrasts crossed its threshold in **any** cell. Neither
clock consistently explains the old single-arrival observation. On ARM
both burst CPU cells flagged with offer versus base, but not versus mark.

The clearer effect is in x86 **traced burst calls**. Adding the offer to
mark raised B1000 / B64 calls by 1.46% / 1.25%, and adding it to wait by
1.42% / 2.35%. In B64, trial versus base added .201 futex calls and removed
.120 epoll waits per reply. Not a native CPU attribution. Trial ARM B64 CPU
was **1.031422 > 1.031350**, a narrow miss, and B1000 p99 **1.032340 >
1.020704**. Against present and Tokio the trial's ARM burst CPU ratios were
1.125 and 1.047 (1,000), 1.164 and 1.067 (64), outside 1.03. These are
pilot observations, not the replacement judge's required rounds or votes.

**Invalid windows.** Four untraced x86 windows failed the first load check
(three invalid loads and a 102.7 µs client p99). All four retries passed;
all 880 timing windows checked 50,000 replies. Of 720 required trace windows,
24 first tries were short, 15 recovered, nine stayed short on x86 host 5
(once 49,998, otherwise 49,999). S1000 lacks offer, pair and trial round 1,
API and direct round 0, old both; S64 lacks API and old round 0. No verdict
for those pairs. This host exited 1, the other four x86 and all five ARM
retry jobs exited 0. The original five ARM link failures exited 1 without
measurements. No third attempt, extrapolation or lost-wake inference.

### Help under load

Worst **trial** held p99 in µs over five hosts, subtracting only recorded
throttling. Each of the 300 clock/host/shape/placement samples retained all
200 observations and had computing progress. Every quota sample throttled.

| Work | Two CPUs | One CPU | Half quota |
| --- | ---: | ---: | ---: |
| Child with source | 2,004 / 2,004 | 1,993 / 2,002 | 1,932 / 1,476 |
| Child without source | 2,073 / 1,997 | 1,990 / 1,993 | 1,922 / 1,472 |
| Forward then block | 1,864 / 1,540 | 1,875 / 1,503 | 1,987 / 1,999 |
| Socket | 197 / 156 | 83 / 92 | 110 / 169 |
| Timer | 67 / 59 | 68 / 55 | 67 / 55 |

No adjusted observation exceeded 3 ms. Worst trial adjusted waits were
2.152 / 2.018 ms; worst direct held p99 2.005 / 2.007 ms. Unadjusted
trial forwarding under quota reached **51.716 / 51.349 ms p99**, up to
51.753 / 51.439 ms. The 3 ms premise requires runnable CPU time. Earlier
local debug smoke included waits above 3 ms; it was not a Linux timing run.
The model (25 alarm states, 24 publication orders, 2,202 busy phases and
14 rejected cuts plus a detached-key tie control), source guards and 245
native tests do not establish a wall-clock or general multi-worker bound.
