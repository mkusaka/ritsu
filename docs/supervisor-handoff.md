# What costs CPU when the listener waits on its caller?

## Before timing

[Design and hostile schedules](supervisor-design.md). Use the round-four
`b49c2505` runtime sources and successful-service [binding](fresh-lifecycle.md#which-thread-accepts)
for direct comparability. Exercise the same transformations on the pinned
client-isolation source separately. This is not a claim that the moving
stream already implements its socket-lifetime contract.

- Isolate first: compare one and two workers, same two server CPUs, caller
  versus worker scheduler CPU from `/proc/.../schedstat`, plus separate
  thread CPU clock probes of the listener polls, the signal back to the
  caller, seat, accept, reap, spawn and child polls. Record an empty probe.
  These scopes can nest; never sum parent and child. Count in another
  rebuilt sysroot with wake stacks, lock retries, role wins and futex
  outcomes. No wall gaps, no timing the counted build. Predict the extra
  worker dominates and reaping is below the saving required to match Tokio.
- Then at most two screens, C before B. Each uses five free GitHub hosts
  per architecture, official Rust 1.101.0, present, moving, Tokio and one
  trial, separate client CPU, paired reversed/rotated A/B labels, five
  rounds per label. H1 64 B in/out, 16 lanes, 500/s, two seconds, both
  fresh and reused. Checked counts including closes, no errors, client CPU
  ≤90%, launch p99 ≤100 µs. Pair only common valid rounds (≥3 per label
  on every host). Average label medians per host, median paired ratios
  separately per architecture. No repeats to recover a miss.
- On **both** architectures require fresh CPU ≤1.03× present and ≤1.00×
  Tokio, p99 no higher than either or unchanged moving. Reused CPU and
  p99 must not regress beyond the moving duplicate spread (median absolute
  A/B difference relative to their mean). Require zero lost help, held
  p99 ≤3 ms on each host, no-help median ≥25 ms, and passing shutdown,
  drain, admission and proof controls with detected faults. Missing evidence
  cannot pass. No production change or new round on a miss.

## Where the CPU went

[Diagnostic 53303838283](https://github.com/mkusaka/ritsu/actions/runs/53303838283)
at `60201b5f`: one free host per architecture, different machines from
round four. All 72 windows on each qualified. Values are means of A/B
medians (three starts each). Native server µs/checked connection from
`schedstat`, one → two workers. Separate thread snapshots bracket the
sample slightly more widely; medians of parts need not sum. The x86-64
server uses siblings, ARM64 two cores; the client shares neither.

| Host / runtime | Total | Caller | Worker sum | Other, two workers |
| --- | ---: | ---: | ---: | ---: |
| V3 present | 44.62 → 45.22 | 16.03 → 16.13 | 28.37 → 28.63 | 0.42 |
| V3 moving | 42.92 → 52.85 | 11.70 → 13.17 | 30.82 → 39.18 | 0.43 |
| V3 Tokio | 35.11 → 41.75 | 10.63 → 10.34 | 24.57 → 31.46 | 0.01 |
| EPYC 9V45 present | 75.81 → 76.30 | 28.70 → 28.94 | 45.94 → 46.17 | 1.14 |
| EPYC moving | 61.14 → 65.60 | 18.14 → 16.83 | 41.67 → 47.54 | 1.23 |
| EPYC Tokio | 54.17 → 91.78 | 17.94 → 19.14 | 36.13 → 72.30 | 0.02 |

**Most of the increase is on workers.** On V3 the moving excess over
Tokio with two workers is about 11.10 µs: 2.83 on the caller, 7.72 on
workers and 0.42 elsewhere. On this EPYC the moving server is already
cheaper. Neither observation decomposes the previous N2 by subtraction.

A separate [poll meter](../perf/supervisor_meter.rs) reads
`CLOCK_THREAD_CPUTIME_ID` on both sides of each synchronous poll or call,
not across suspension. A forwarding waker times signaling the root.
Two-worker µs per checked connection, inclusive; empty is one clock pair.
Root includes accept, seats, submit and reaping, child includes registration
attendance. Do **not** sum or subtract these from the native run. For
example the meter raised V3 moving total to 59.46 µs.

| Host / runtime | Root | Signal | Accept | Seat | Submit | Reap | Child | Attend | Empty |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| V3 present | 14.48 | 0.26 | 6.21 | 0.29 | 3.64 | 0.85 | 25.62 | — | 0.21 |
| V3 moving | 14.77 | 2.47 | 4.64 | 0.31 | 3.74 | 0.96 | 27.59 | 0.24 | 0.26 |
| V3 Tokio | 10.78 | 2.52 | 7.38 | — | 2.00 | — | 17.63 | — | 0.24 |
| EPYC present | 25.04 | 0.56 | 13.58 | 0.56 | 3.16 | 1.41 | 42.33 | — | 0.45 |
| EPYC moving | 20.22 | 3.04 | 8.56 | 0.55 | 3.44 | 1.44 | 34.21 | 1.46 | 0.61 |
| EPYC Tokio | 20.28 | 2.94 | 12.70 | — | 3.63 | — | 39.07 | — | 0.60 |

Every 1,000 replies took 1,000 root polls, 1,000 signals, 2,000 accept
polls and 1,000 submits. Ritsu polled for seats 1,000 times and probed
joins 2,000 times. Moving needed about 1,997 child polls on V3 (1,743
on EPYC), versus about 1,004 and 1,002 on present and 1,000 on Tokio.
V3 moving child CPU rose from 21.41 to 27.59 µs while signal, submit and
reap changed by −0.15, −0.09 and +0.06 µs. The submit scope includes
publication, not all subsequent queueing. This is not the cost of two
isolated futex syscalls.

### Counted V3 server

Separate rebuilt sysroot, 1,000 H1 connections per A/B label. Group the
`operations.jsonl` totals and expand `*.reasons.csv` PCs in `*.callers`.
Use the symbols and operation names, not the earlier external fixture's
phase labels. `lock_contended` counts failed fast acquisitions, not spins;
`wait_retry` counts EAGAIN/EINTR syscall returns. Neither is a timing.

| Count, A/B | Present | Moving | Tokio |
| --- | ---: | ---: | ---: |
| SeqCst loads + RMW attempts | 263770/264469 | 368057/367912 | 203716/202409 |
| Mutex acquisitions | 70309/70403 | 70179/70152 | 47634/47207 |
| Contended fast paths | 18/432 | 1/3 | 70/66 |
| Futex wake successes (misses) | 1000/1001 (0/1) | 2001/2004 (0/1) | 2000/2000 (0/0) |
| Futex waits (retry returns) | 1000/1001 (0/0) | 2201/2204 (0/0) | 2000/2000 (0/0) |
| Worker event-role wins | — | 1997/1995 | 2904/2797 |

Neither moving nor Tokio's caller won the driver role. Moving workers
signaled the caller 1,000/1,000 times, the caller told a worker 1,000/997
times. Only **0/2** wakes came from registration; the persistent listener
already has coverage. The rest: clock 1/2, lookout attendance 0/2, mutex
0/1. Tokio signaled its caller 1,000/1,000 times and split the other
1,000 between remote submission (875/790) and search relief (125/210).
The extra moving waits are not 200 new wake deliveries. Both Ritsu arms
reaped 1,000 children in 2,000 probes. `Next::drop` withdraws the parent's
registration before waiting on accept. No completion wake appeared in the
stacks. C targets that bookkeeping, not an imaginary extra round trip.

The first x86-64 counter build failed (Cargo 101) because the x86 libm
feature cache in `compiler_builtins` could not call the injected atomic
probe. Use portable builtins only in its rebuilt diagnostic sysroot. The
native and poll passes above completed before the error.

### Counted x86-64 retry

[53305981813](https://github.com/mkusaka/ritsu/actions/runs/53305981813)
at `69308c66` ran on a **different** CPU, Xeon Platinum 8573C. All 72
native and metered and six counted windows qualified. Keep it separate
from the EPYC. Native total µs/connection, one → two workers: present
83.39 → 87.98, moving 83.29 → 98.51, Tokio 74.93 → 102.84. Moving caller
25.18 → 24.88, workers 57.08 → 72.70. Metered child 41.29 → 56.02,
signal 3.05 → 3.10, submission 3.81 → 3.53, reap 1.57 → 1.63. Tokio's
two-worker signal and submission were 2.95 and 3.11. A clock pair cost
0.39 moving and 0.38 Tokio. Once again the extra CPU was mostly on workers.

Per 1,000 connections, A/B labels:

| Count | Present | Moving | Tokio |
| --- | ---: | ---: | ---: |
| SeqCst loads + RMW attempts | 275907/275184 | 363815/364395 | 205900/204936 |
| Mutex acquisitions | 73921/73708 | 69488/69587 | 48172/47846 |
| Contended fast paths | 94/77 | 0/1 | 352/417 |
| Futex wake successes (misses) | 1000/1000 (0/1) | 2003/2003 (0/1) | 2000/2000 (1/2) |
| Futex waits (retry returns) | 1000/1000 (0/0) | 2203/2203 (0/0) | 2000/2000 (0/0) |
| Worker event-role wins | — | 1963/1969 | 3037/2965 |

Again no caller role wins, 1,000 root polls in each and 2,000 Ritsu probes
for 1,000 joins. Moving woke the caller 1,000/1,000 times, a worker from
submission 1,000/998 and from registration 0/2; clock and lookout added
three on each label. Tokio's 1,000/1,000 worker wakes split 874/903
submission and 126/97 search relief. The difference from Tokio is not
another signaling phase, nor a retry storm.

## Screen C: bounded reap

Apply [the same edit](../perf/supervisor_trial.py) to the disposable
moving replay and to `d6501f71` for public socket tests and proof controls.
Reap when at least `min(32, max_connections)` handles remain; also harvest
ready keys before forced counts. No admission or permit release is tied
to a reap. Predict fewer eager waker installations but insufficient CPU
savings to match Tokio on ARM64. Use the predeclared limits above.

## Screen B: lend acceptance, not shutdown

Test B alone, with the original reaping. The [pump](../perf/supervisor_pump.rs)
borrows a pinned future for one poll at a time. The caller can take it
from the slot when idle, even if a handler has blocked the only worker.
No lock spans a poll. An active poll must publish before checking for
stop or return its state through the task result. The caller records its
stop observation before waiting for handback, and owns grace, abort,
handler sealing and drain. A permanently blocked **pump poll** itself
cannot hand back. This is not preemption or a proof of drop equivalence.

The [disposable binding](../perf/supervisor_trial.py) lends the moving
root an uncharged ordinary task entry, subject to normal runtime closure,
not a cleanup sweep. Scoped callers stay inline. This is not a general
uncharged spawn API. The pinned public runtime has no such entry: use
ordinary spawn there and fall back to the caller on refusal or pending
child submission. This checks socket ownership, not equal runtime capacity
under arbitrary concurrent submissions. An implementation would need to
bind the borrowed entry to a real root and account for its retirement.

Additional [hostile schedule](../perf/supervisor_rescue.rs): two workers,
one task place, first handler wakes the pending second accept from its own
poll, then blocks for 50 ms. Measure to the next accept poll, record
whether a different worker ran it, require all 200 turns to complete,
p99 ≤3 ms and a 40-turn `watch(None)` plant median ≥25 ms. Also force
abort with a single blocked worker; the caller must report it running
before releasing it. Keep the ordinary held-turn test separately. Predict
that moving acceptance saves the round trip, not enough child CPU to
match Tokio on ARM64. No change to native limits or host counts.

## Reproduction

On [the prototype workflow](../.github/workflows/prototype.yml), select
`groups=[]`, `checks=false`, `replacement_pilot=fresh-spawn-pilot`.
`only=lifecycle-supervisor` runs the diagnostic; `supervisor-batch` and
`supervisor-pump` each select a [single screen](../.github/workflows/supervisor-screen.yml).
The latter first run tests and the production proof controls on a separate
`d6501f71` archive. They do not verify the trial's new control flow.
Download a completed screen with `gh run download RUN -D results/RUN`
and use `python3 perf/supervisor_report.py results/RUN batch` (or `pump`).
The first `candidate` digest in `binaries.txt` identifies unmodified moving,
the last the trial. `native.jsonl` labels them separately. Do not promote
partial host medians, a missing control or an unavailable proof to a pass.
