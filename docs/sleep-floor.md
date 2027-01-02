# Can the last worker keep its own deadline?

**Yes for serial CPU, no for the whole screen.** Waiting on the polling
worker cut CPU by about 70% against the moving base. It beat Tokio on all
six hosts and cost about 1.3 µs more than a bare timed wait. [Reject this
version](#six-host-results): late returns, concurrent CPU and echo regressions
remain. The held tests met 3 ms; they do not prove a general time bound.
The [parts pilot](sleep-parts.md) tests the two clocks and repairs separately.

## Floor and pilot rules, before measurement

One **isolated, serial, actually blocking** 1 ms sleep in a live Linux reactor
needs one entry to relinquish the CPU with a finite timeout, one expiry that
makes the same thread runnable, and two scheduling boundaries (out and back,
possibly via idle). That is one voluntary switch charged to the sleeper, not
two. No peer wake, self-notification or separate timer arm is necessary. A
shared queue still needs a persistent interrupt for a racing publication, not
a write when nothing arrives. This is not a lower bound per timer in a batch,
for a busy runtime, or for spinning. It assumes a vDSO monotonic clock, no
signals and prompt kernel service. [The probe](../perf/sleep_floor.c) measures
the cost of that path, not a universal minimum CPU time. It does no scheduling
or rescue. No thread CPU attribution here; that is a separate experiment.

## What the other schedulers wait for

- [Tokio 1.55.0](https://docs.rs/crate/tokio/1.55.0/source/src/runtime/time/mod.rs)
  and [Mio 1.2.6](https://docs.rs/crate/mio/1.2.6/source/src/sys/unix/selector/epoll.rs)
  are the baseline lock. Compared with checkout `a5f315c9` (1.55.1), the
  multi-thread worker, parker, time driver and time source match; I/O driver
  changes include ring setup, not used by this probe. One worker wins the
  driver lock; losers sleep on condition variables. A new earliest wheel
  entry can write eventfd even on that worker. A notification return, then a
  timed epoll wait, then wheel expiry and a local runnable need no peer.
  Ceiling the deadline to a tick, then rounding the remaining wait up to
  whole milliseconds, coalesces deadlines but can turn 1 ms into about 2 ms.
- [Go 1.27.3](https://github.com/golang/go/blob/go1.27.3/src/runtime/time.go)
  parks the goroutine **before** resetting its reusable timer. A P checks
  its heap; thieves can check other heaps. One M without a P wins `lastpoll`
  and [blocks to the earliest known time](https://github.com/golang/go/blob/go1.27.3/src/runtime/proc.go).
  An earlier deadline can break that wait via coalesced eventfd or wake an
  idle P. [Linux netpoll](https://github.com/golang/go/blob/go1.27.3/src/runtime/netpoll_epoll.go)
  uses integer ms, truncating longer waits but giving a positive fraction at
  least 1 ms. The heap rechecks time, runs due callbacks and readies Gs; a
  different M can run them. Neither a second wake every time nor a 3 ms
  cooperative-poll rescue guarantee follows. This is source evidence only.
- [Present Ritsu](../crates/ritsu/src/io/worker.rs) has one owner per queue:
  arm timerfd, epoll, expire the ordered due prefix and repoll there. Its
  relief thread cannot move started futures. The [moving base](task-core-idle.md#one-task-and-one-deadline)
  instead covers registration while user code can still block. The timerfd
  is independently advanceable and avoids epoll timeout slack. A direct
  `epoll_pwait2` folds the arm into the wait but permits kernel slack; keep
  timerfd for racing advances and longer waits. Neither fires tasks early:
  check full instants and collect due entries together. Do not round up a
  1 ms request to buy CPU or change the host slack.

## Two rules and their breaking schedules

1. **Defer every worker registration to park** (as in the counts-only
   `ea294dd9` direction). A polls with a foreign waker, then waits for that
   very wake. A 10 ms patrol is nearly 9 ms late. Reject even if counts win.
2. **Only defer the running task's own waker.** Publish the store and hasten
   any incumbent as usual. Require the same driver, no visible queued or
   pinned work, and `will_wake` matching the actual worker poll. A cannot
   legally repoll itself until it yields. This is the part of Go's
   order that carries over. A foreign registration (even behind an earlier
   self deadline) or renewal needs independent cover. On return try the
   normal queue/offer/token-checked park before running anything else. If
   work, a token, a private bell or a self-wake prevents that, transfer to
   the existing gate first. Commit under that gate before scanning, and
   collect and restore coverage on **every** exit before callbacks. Never
   confuse a transient role with a committed wait. Cancellation can leave
   a harmless extra return.

   A can also enqueue a child and then block, even just after a quiet sample.
   Offer a single movable spawn or wake from the running poll immediately;
   do not solicit B for the single expiry delivered outside a poll. A sleeper
   publishes its bit and rechecks offers; a searcher must finish its search.
   Call one sleeper unless a search is already in progress. B must expose
   any remaining movable work before its own potentially blocking poll and
   repeat the rule for a late publication. With a live source, a computing
   peer can just miss the start of a turn: sample once, then steal on the
   unchanged turn. Two 1 ms patrols plus two 100 µs turn boundaries leave
   800 µs for overhead. There must be a free worker; if all polls
   block, the lookout can rescue events, not execute a task. OS dispatch,
   visibility, lock progress, callback return and adequate CPU are premises,
   not a wall-time theorem. The [boundary model](../scripts/models/self_wait.py)
   is a schedule check, not a refinement proof.

## Screen

Use `8e048a96` as moving control, present and pinned Tokio, two workers,
three free Ubuntu 24.04 hosts per architecture, stable Rust 1.101.0. Rotate
arms within host, compare matched rounds there before taking architecture
medians. Report missing or invalid comparisons as partial, no outlier cuts.
Predict about 1.1 calls (one wait plus adaptive checks), CPU between the
probe and Tokio and no new per-frame call. Judge separately: ≤2.7 calls
and ≤Tokio CPU per sleep, ≤6.8 calls per HTTP/1.1 request, no worse echo
calls, CPU or p99 versus base, no lost help and every adjusted held p99
≤3 ms. Report lateness after 1 ms at p99 **and maximum** against 100 µs,
including concurrent overload. No freeze, adoption or change of gate.

Dispatch `prototype.yml`, `replacement_pilot=alarm-screen`, `groups=[]`,
`checks=false`. Keep `samples.csv`, placement, environment and raw holds.
Three rounds: 100 warmup and 3,000 measured probe waits, process CPU;
serial untraced child user + system CPU slope 500→3,000, calls separately
with `strace -f -c` 500→1,000. Same counts and CPU method for the pinned
`43cf6c08` HTTP rehearsal with the wait and offer changes ported, not a
public switch. Registration-only is an extra count control. Time a separate
1,000-resume series and populations of 100 and 10,000 tasks released together
(50→500 and 10→60 sleeps/task for CPU, 50→100 and 3→6 for calls; lateness
from the long untraced run). A population is not a promise that 10,000
registrations fit in 1 ms. Include timestamp and sample handling there.
Report nonpositive slopes as unresolved. Five rotated untraced 10 s rounds
per echo cell after 500 ms warmup, 5k single and burst at 64 and 1,000
connections with disjoint load generation and existing `small_load_ok`.
Use all five common rounds or label partial. Three separate moving-pair
counts. For each of two assigned logical CPUs, one CPU and half quota:
200 blocks each for the short child, foreign timer and socket under 100 µs
compute, subtract observed throttling only, require throttle evidence at
half. Reject any lost sample. These are observations, not a proof.

## Six-host results

[Free run 53248045086](https://github.com/mkusaka/ritsu/actions/runs/53248045086)
measured `4dccfc0052b814512f9f6104903aec513c34734588ef938c156cea24e453a212`.
All six artifacts match the revision, compiler and placement. Linux
7.0.0-1020-azure, inherited 50 µs slack, Xeon 8573C, EPYC 9V74 and 7763,
three Neoverse N2. **All six jobs exited 1**: 48 invalid concurrent count
slopes and two short traced echo windows, detailed below. The harness kept
sampling after each rejection. No retries. The untraced samples are complete.

Below, x86-64 / ARM64. In each `alarm-screen-*/samples.csv` divide `cpu_ns`
and `syscalls` by `replies`, not `observations`; convert ns to µs. Echo
`timing` values are already per reply. Use each host's median of common
rounds, divide on that host for ratios, then take the median of the three
hosts. Ranges are host variation, not confidence intervals. `ritsu` is
present, `before` the moving base, `after` the trial and `ring` the earlier
registration control. Counts come from separate traced processes and are
not native wake rates.

### One outstanding sleep

| Arm | CPU µs/sleep | CPU / probe | Calls/sleep | p99 late, µs | Worst late, µs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Bare epoll | 6.63 / 2.24 | 1 / 1 | 1 / 1 | 68 / 59 | 1,614 / 745 |
| Present | 8.22 / 3.52 | 1.25 / 1.61 | 2.106 / 2.102 | 21 / 11 | 1,041 / 212 |
| Tokio | 9.51 / 4.14 | 1.44 / 1.86 | 3.028 / 3.038 | 1,121 / 1,111 | 1,887 / 1,209 |
| Registration | 20.88 / 9.88 | 3.11 / 4.49 | 4.904 / 4.106 | — | 52 / 26 |
| Moving base | 27.73 / 11.78 | 4.18 / 5.34 | 8.930 / 7.364 | 25 / 12 | 1,903 / 473 |
| Self wait | **8.12 / 3.51** | **1.17 / 1.60** | **1.110 / 1.112** | **69 / 61** | **1,229 / 1,143** |

All 54,000 measured probe waits returned by timeout, with 54,000 voluntary
and zero involuntary switches. The one syscall is by construction, excluding
setup and accounting. Host CPU ranges were 6.08–7.98 / 2.16–2.27 µs for
the probe and 7.72–9.34 / 3.45–3.58 for the trial. Paired excess over the
probe was 1.36 / 1.29 µs. Trial CPU was 0.829 [0.812–0.868] / 0.849
[0.790–0.859] of Tokio, lower in all 18 rounds, and 0.278 / 0.298 of base.
It did not beat present on every host. Worst trial count: 1.122 / 1.120.

The [core lane's role traces](https://github.com/mkusaka/ritsu/blob/6c9df2bc/docs/serial-sleep-cost.md#who-did-the-work)
found a second worker waking without expiring or resuming the task in
89.2% / 89.6% of marked native sleeps at `f5245e3f`. Its timing controls did
not find a CPU benefit from Tokio's later return. Do not transfer its CPU
values to these hosts. Here the base spent one timerfd arm, 1.704 / 1.484
epoll calls and 6.226 / 4.880 futex calls per sleep. The trial spent one
`epoll_pwait2`, no steady arm and 0.110 / 0.112 futex calls. That fits an
occasional adaptive check, not a second full wait per sleep. It does not
identify the futex caller or prove the absence of peer wakes. Present paid
one arm and about 1.1 waits; Tokio about two waits and one write.

Runtime p99 uses `sleep-1`; worst is the maximum over that series and the
independent `sleep-lateness` series where available. Of nine windows per
architecture, trial maxima exceeded 100 µs in five x86-64 and six ARM64
`sleep-1` windows, and three and four independent windows respectively.
One x86-64 p99 reached 116 µs. Even the bare probe exceeded 100 µs in
six x86-64 and eight ARM64 windows. The roughly 50 µs shift at p99 from base is
consistent with epoll timeout slack, not an explanation for millisecond
outliers. The opt-in Rust build selects `rustix/linux_5_11` for epoll,
including I/O waits; only a minimum within 1 ms uses the timeout instead
of arming timerfd. This does not establish compatibility on older kernels.

### Many sleepers

| Tasks | Arm | CPU µs/sleep | Calls/sleep | p99 late, µs | Worst late, µs |
| ---: | --- | ---: | ---: | ---: | ---: |
| 100 | Present | 0.706 / 0.688 | 0.040 / 0.065 | 31 / 17 | 569 / 449 |
| 100 | Tokio | 0.829 / 1.405 | 0.287 / 0.329 | 1,175 / 1,207 | 1,250 / 1,336 |
| 100 | Base | 1.458 / 2.034 | 0.296 / 0.480 | 46 / 30 | 216 / 636 |
| 100 | Self wait | 1.017 / 1.303 | 0.247 / 0.300 | 117 / 105 | 1,520 / 782 |
| 10,000 | Present | 0.704 / 0.601 | — | 2,333 / 3,627 | 6,373 / 7,880 |
| 10,000 | Tokio | 0.521 / 1.124 | — | 2,517 / 5,605 | 5,247 / 7,299 |
| 10,000 | Base | 0.869 / 1.161 | — | 5,908 / 9,602 | 19,932 / 16,218 |
| 10,000 | Self wait | 0.884 / 1.279 | — | 5,819 / 10,512 | 19,887 / 17,096 |

The isolated floor does not apply when one wait can serve many tasks.
At 100, trial CPU / Tokio was 1.227 [1.120–1.267] / 0.887 [0.866–0.939].
At 10,000 it was 1.696 [1.457–1.698] / 1.139 [1.133–1.187]; even against
base it was 1.009 / 1.066. Every concurrent trial p99 missed 100 µs.
With ready work the trial cannot rely on a quiet park. The extra poll
bookkeeping, timer scans, queue contention and sampling costs were not
isolated. The data do not price each one.

At 10,000, 24 of 36 count differences on **each** architecture were
nonpositive, including seven x86-64 and all nine ARM64 trial pairs. No four-arm round
survived. For scale only, take the `long` field or the second total in each
`no positive concurrent call slope` job log and divide by 60,000. Across
**all** windows the trial's gross rate including setup was 0.056 / 0.059
(median of host medians), at most 0.102 / 0.088. This post hoc check cannot
replace the failed slope. Counting just the positive subset would bias the
answer. A future count needs a steady window after the release wave.

### HTTP and echo

HTTP/1.1 calls/request were 6.220 / 6.214 present, 7.178 / 7.208 registration,
5.264 / 5.232 base and **4.266 / 4.248 trial** (worst 4.354 / 4.280). The
ported trial used about one epoll call instead of two, without a futex surge.
CPU µs/request was 26.95 / 23.28 present, 26.49 / 22.44 base and 26.48 /
23.25 trial, or 1.000 [0.977–1.028] / 1.036 [0.920–1.073] of base. This
is an adapter rehearsal, not a result on a released moving HTTP stack.

Echo below is trial / base. Parentheses count **hosts worse** out of three;
ratios over one miss the strict screen, even if small enough to be noise.
All 480 timing windows passed the load checks. The two starred x86-64
counts are partial: host 3 checked 49,999 of 50,000 trial replies in round
1 at 1,000 connections and round 0 at 64. Use only the two remaining pairs
on that host. Do not infer a lost wake from a short trace.

| Paced echo | Calls/reply | CPU/reply | p99 |
| --- | ---: | ---: | ---: |
| Single 1,000 | 1.0077* (3) / 1.0073 (3) | 0.9997 (1) / 1.0141 (2) | 1.0376 (2) / 0.9938 (1) |
| Single 64 | 0.9997* (1) / 0.9998 (1) | 1.0067 (3) / 1.0222 (3) | 1.0082 (2) / 1.0377 (3) |
| Burst 1,000 | 1.0099 (3) / 1.0090 (3) | 1.0116 (3) / 1.0064 (2) | 0.9909 (0) / 1.0063 (3) |
| Burst 64 | 1.0067 (3) / 1.0191 (3) | 1.0101 (3) / 0.9969 (1) | 1.0000 (1) / 1.0000 (1) |

Single-64 CPU rose on every host and its ARM64 p99 ratio ranged from
1.003 to 1.042. Burst-64 futex calls/reply went from 0.463 / 0.600 to
0.492 / 0.694. The separate scheduler windows still saw about 0.020
lookout returns/reply for both shapes at 64, unlike the [active clock](task-core-swap-checks.md#one-active-clock-results).
All arms had zero scheduling activations in both two-second idle windows.

### Blocking polls

Worst trial held p99 over three hosts, µs. Task measures a child's start;
socket and timer measure a foreign callback, not the blocked task resuming.
Timer starts at its due time. The half quota was 50 ms per 100 ms on one
CPU. All half-quota samples recorded over 9.94 s of throttling.

| Held work | Two CPUs | One CPU | Half quota |
| --- | ---: | ---: | ---: |
| Task | 2,006.3 / 2,007.2 | 1,993.9 / 1,989.4 | 1,955.5 / 1,952.4 |
| Socket | 154.8 / 163.4 | 78.4 / 68.8 | 83.8 / 109.5 |
| Timer | 66.3 / 60.5 | 65.1 / 57.6 | 56.5 / 50.3 |

No losses in 10,800 trial observations or the same number on base. All
held p99s were below 3 ms, even before subtracting throttling. The half
quota task median of p99s still rose from 1,722 / 1,820 to 1,930 / 1,952 µs.

**Limits of the protocol.** The tests keep a far timer live. Without any
live source, a computing worker may check time only every 32 turns; at
100 µs per turn that alone can exceed 3 ms. Also, a forwarding waker
*outside* a poll can publish one task just after a slow lookout sample
and then block inside the callback. The in-poll offer does not cover that
schedule. A callback that fails to return violates the model premise.
The [original model](https://github.com/mkusaka/ritsu/blob/4dccfc00/scripts/models/self_wait.py) checks 25 alarm states, 12
publication orders and 1,101 busy phases, rejecting 11 broken variants;
it does not verify the Rust handoff or OS timing. The two [native tests](../crates/ritsu-core-proto/src/runtime/self_wait.rs)
exercise changed and additional observers and a child without a lookout.

**Reject the combined change.** A second worker need not wake on every
serial sleep. What remains open is whether the saving survives tighter
wake timing and busy queues without adding cost to ordinary polls. Require
complete counts, the same limits and a check of the callback and bare-worker
schedules before reconsidering. No default change or freeze.
