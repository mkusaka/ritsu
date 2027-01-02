# Where serial 1 ms sleep spends CPU

## Criteria before tracing

The [help sweep](help-cost.md#results) left the excess with regular looks
turned off. Use `f5245e3f`, two workers, three free hosts per architecture.
Run native, no regular looks, fixed 1 ms looks, present and Tokio. Do not
change alarm, I/O or wake policy. Run a paired timing control with Tokio's
requested delay shortened until its observed duration resembles Ritsu's,
and lengthen native and present to about Tokio's observed duration. Report
actual completion times, not parameters alone. Predict that a longer wait
increases CPU only if it gives the background thread more opportunities to
run. A timing intervention that does not match the elapsed sleep is not a
matched-latency estimate.

Collect independent windows: untraced process user/system time, thread CPU
and voluntary/involuntary switches; CPU-clock stack samples on a separate
plain process; and per-thread syscall traces joined to marked registration,
expiry and resumption. The trace build adds only role markers, including the
pinned Tokio dependency in the disposable archive. Never time it as the
product. Report `/proc` thread user/system ticks at their native resolution;
process user/system microseconds and thread scheduled nanoseconds are
independent cross-checks. Tracer-induced wake schedules are not native rates.

Predict that a short already-committed lookout wait can avoid the direct
peer call; a slow or absent regular look more often causes both a peer
request and the deadline signal. Look for this difference in the actual
request paths rather than inferring it from lower CPU. To attribute the CPU
excess, assign sampled on-CPU stacks to disjoint timer, event, wake/scheduler,
lookout or probe work; calibrate these proportions against untraced CPU.
Thread totals and syscall counts are checks, not additive CPU costs. Require
at least 90% of the excess over present to be covered by named parts, and
report unknown stacks, accounting gaps and perturbation explicitly. Leave
ARM64 burst alone. Do not pilot a repair without evidence that it can reach
≤2.7 calls/sleep, ≤6.8 per HTTP request, no echo regression and held p99 ≤3 ms.

## Results

[Run 53241812542](https://github.com/mkusaka/ritsu/actions/runs/53241812542)
used harness `b6d85449`, base `f5245e3f`, Rust 1.101.0 and three hosts of
each architecture. Each host completed three 30,000-sleep plain windows
per arm and a 500-sleep role trace per core/clock. The profiler is separate:
ARM64 returned `cpu-clock:H: PMU Hardware doesn't support
sampling/overflow-interrupts` for all five arms on all three hosts. A green
capture job is not evidence that the stack attribution succeeded.

### CPU and the value of Tokio's later resumption

Values are x86-64 / ARM64, medians over host medians. Total, user and
kernel columns are independent medians; user plus kernel need not add to
the displayed total. These are untraced process costs including amortized
initialization, not system-wide IRQ CPU. `Late` changes only the requested
sleep duration. The units are µs per completed sleep or µs to resumption.

| Arm | Total CPU | User CPU | Kernel CPU | Mean resumption | p99 resumption |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native | 18.77 / 11.63 | 5.59 / 3.56 | 12.09 / 7.99 | 1015 / 1006 | 1023 / 1010 |
| Looks off | 20.02 / 12.40 | 5.89 / 3.68 | 12.89 / 8.47 | 1015 / 1006 | 1022 / 1011 |
| Fixed 1 ms looks | 12.42 / 6.49 | 4.39 / 3.12 | 7.08 / 3.32 | 1014 / 1007 | 1023 / 1011 |
| Present | 8.09 / 3.56 | 2.54 / 1.41 | 4.82 / 2.07 | 1014 / 1006 | 1025 / 1010 |
| Tokio | 10.20 / 4.20 | 4.58 / 1.85 | 6.49 / 2.35 | 2073 / 2056 | 2139 / 2111 |
| Tokio fast | 8.12 / 3.93 | 2.99 / 1.73 | 4.30 / 2.22 | 1064 / 1055 | 1083 / 1062 |
| Present late | 10.12 / 4.43 | 3.87 / 1.80 | 7.31 / 2.90 | 2122 / 2107 | 2134 / 2112 |
| Native late | 26.00 / 11.87 | 7.70 / 3.87 | 15.10 / 8.21 | 2123 / 2107 | 2140 / 2112 |

Tokio fast requested 0 µs but actually waited about 1.06 ms with its
wheel, still ~50 µs longer at the mean than present. Tokio's ordinary
~1.05 ms additional mean wait **increased** CPU on every host versus this
shorter Tokio arm: the same-host median difference was +2.08 / +0.27 µs
(ranges +0.79–12.84 / +0.18–0.39). Extending present to Tokio's p99 added
+1.52 / +0.87 µs (+1.36–14.44 / +0.66–0.97). Extending native added
+1.03 / +0.25 µs (+0.06–15.23 / −0.11–0.42). This does not identify how
much of the sizable x86-64 host variation is idle entry or the timer wheel.
It does refute the claim that the later p99 bought a CPU saving in these
paired controls.

### Per-thread CPU and switching

`w0`, `w1` are creation order, not necessarily the same functional role
on each host. Each tuple is scheduled CPU / user ticks converted to µs /
kernel ticks converted to µs / voluntary / involuntary switches per sleep.
Use `/proc` thread ticks at their native resolution (a rounded zero is not
proof of zero CPU). The lookout is a separate thread in the prototype;
present uses a separate reactor. Main scheduled ≤0.004 µs/sleep at these
medians; its measured switch rate rounded to zero.

| Arm | x86-64 w0 | x86-64 w1 | x86-64 lookout/reactor | ARM64 w0 | ARM64 w1 | ARM64 lookout/reactor |
| --- | --- | --- | --- | --- | --- | --- |
| Native | 6.86/2.00/4.33/.956/.017 | 7.65/2.00/4.67/.955/.017 | 3.58/.67/2.33/1.024/0 | 4.78/1.33/3.00/.946/.018 | 4.79/1.33/2.67/.948/.020 | 2.02/.33/1.33/1.027/0 |
| Off | 7.45/2.00/4.00/1.003/.007 | 8.93/2.33/5.33/1.002/.008 | 3.68/.67/2.67/1.009/0 | 5.43/1.67/3.67/.999/.018 | 4.58/1.33/2.67/1.000/.023 | 2.08/0/1.67/1.034/0 |
| Fixed 1 | 3.42/1.33/1.67/.507/0 | 3.51/1.33/1.67/.501/0 | 5.21/1.00/3.67/.956/0 | 2.03/1.00/.33/.518/0 | 1.68/1.00/.67/.483/0 | 2.47/0/1.67/.954/0 |
| Present | 7.37/2.33/4.33/1.000/0 | 0/0/0/0/0 | .64/0/.33/.101/0 | 3.19/1.00/1.67/1.000/0 | 0/0/0/0/0 | .31/0/0/.100/0 |
| Tokio | 10.13/4.33/6.33/1.015/0 | .002/0/0/0/0 | — | 4.12/1.67/2.00/1.015/0 | .002/0/0/0/0 | — |

### Who did the work

Join `SLR`/`SLX` and kernel waits between `SLA i` and `SLP i` in the
thread traces. All 1,500 sleeps per architecture and arm had one observable
registration and expiry mark. In native/off/fixed-1, the **same worker**
registered, waited in epoll, took expiry and polled ready in
1,492/1,490/1,486 x86-64 sleeps and 1,498/1,500/1,500 ARM64 sleeps.
In present, registration, expiry and ready were always on the owner;
1,317 / 1,333 had just one eligible blocking epoll return before expiry,
otherwise the separate reactor also returned. Tokio used the same worker
for all four steps in 1,497 / 1,497; the three others registered on the
peer and switched to the event worker. Watch and actor assignment use
recorded blocking returns, not role bits. The two unmatched off-arm
x86-64 waiter assignments are kept unknown or ambiguous.

Calls below are **marked strace** rates, x86-64 / ARM64. Count per-sleep
windows and exclude marker writes. `Wait` means futex `WAIT_BITSET` and
`wake` means futex `WAKE`; only entries ≥0.02 per sleep on either
architecture are listed. They locate work, not native rates or cost
weights. In particular, the tracing made the prototype use roughly two
epoll waits and 12–13 total calls per sleep. The earlier [deadline-aware
comparison](task-core-swap-checks.md#event-waiter-alarm-cover-pilot)
measured 5.538 / 5.402 calls in its lower-instrumentation count window;
that was a different revision. Do not use the marked rates as a gate.

| Arm | Ready poll worker | Other worker | Lookout or separate reactor | Total traced calls | Second worker woke but did not expire or poll |
| --- | --- | --- | --- | ---: | ---: |
| Native | epoll 2.00/2.00, timerfd arm 1.00/1.00, wake 2.87/2.81, wait .021/<.02 | wait 1.78/1.79, wake .91/.90 | wait 2.70/2.61, wake .83/.84 | 12.10/11.95 | 89.2%/89.6% |
| Off | epoll 1.99/2.00, arm 1.00/1.00, wake 3.18/3.07 | wait 1.98/2.00, wake 1.01/1.00 | wait 2.89/2.72, wake .93/1.00 | 13.00/12.78 | 99.3%/99.9% |
| Fixed 1 | epoll 1.99/2.00, arm 1.00/1.00, wake .26/.23 | wait .10/.09, wake .05/.04 | wait 1.44/1.32, wake .13/.07 | 4.99/4.75 | 5.1%/4.4% |
| Present | epoll 1.00/1.00, arm 1.00/1.00 | — | epoll .13/.11 | 2.13/2.12 | 0%/0% |
| Tokio | epoll 2.03/2.03, eventfd write 1.00/1.00 | — | — | 3.03/3.03 | 0%/0% |

With fixed 1 ms looks, **95.6% on both architectures** of enrollments
were `Waiting`: the already programmed lookout wait was early enough.
With looks off, **1,499/1,500** per architecture were `Shorten`: the very
long regular wait did not cover the new deadline. That route both calls
for peer attendance and notifies the lookout, even though the registering
worker almost always goes on to cover the timer itself. Native spends
about 90% in the same `Shorten` path. Fixed 1 saves CPU despite *increasing*
lookout CPU: it avoids most of the extra-worker wakeups and activity on
the registering worker, rather than moving expiry to another worker.

### Coverage and disposition

The thread CPU and switch totals name where the work is charged, but do
not assign a CPU time to each timer, futex or event call. On x86-64,
normalize stack proportions to each host's untraced process total, then
subtract present within that host. Native excess was 10.68, 18.79 and
4.86 µs; the named portions were 3.65, 9.00 and 9.15 µs, respectively.
The third estimate exceeds its excess because more of the control stack
budget was unknown; it is not a successful closure. The named buckets
include the lookout (2.92–6.72 µs excess), alarm gate/attendance
(0.22–1.45 µs), and wake/scheduler (0.12–2.50 µs), not separately timed
system calls. Unresolved/truncated stacks, notably kernel frames without
symbols on worker threads, account for 7.04 and 9.79 µs of excess on the
first two x86-64 hosts. With looks off, the observed excess was 11.93,
20.62 and 4.70 µs; the named estimates were 17.25, 26.76 and 5.21 µs.
All three overshoot because the absolute unknown stack budget moved by
−5.32, −6.14 and −0.51 µs from present. These offsetting unknowns do not
establish closure either. ARM64 has thread-level accounting and the role
trace but no usable CPU stacks to allocate its 7.53–8.29 µs native or
8.19–8.84 µs off excess by mechanism. **The 90% attribution requirement
is not met.**

**No repair follows at the existing limits.** Removing most peer rings
with the fixed 1 ms clock still leaves the queue wait, timerfd arm and
lookout coverage; its marked 4.75–4.99 calls/sleep do not establish 2.7
native calls. The prior one-clock trial got to 2.05 calls but exceeded
6.8 HTTP calls and raised echo CPU. The data do not identify a change
that can remove the remaining calls and CPU without repeating a rejected
alarm attendance design or moving cost into HTTP, echo or held help.
No repair, qualification run or freeze.
