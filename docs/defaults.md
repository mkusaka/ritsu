# Default I/O driver and worker backend

> [Replay with time-bounded polling](defaults-replay.md) clears the busy-worker
> limit but misses the periodic timer limit. Both defaults remain unchanged.

Measured on 2026-12-27. Neither default changes.

| Question | Candidate | Decision | Reason |
| --- | --- | --- | --- |
| Who waits for sockets | `IoDriver::Worker` | Keep the reactor thread | On a worker with CPU-bound tasks, p99 of its sockets rose 5 to 7 times. Every other limit was met |
| Worker backend | `Embedded` with a size limit | Keep `Mutex` | More CPU, longer tails and slower spawns from a worker |

The worker driver was clearly better everywhere else. It is worth fixing its
one failure and measuring again. See [what would change this](#what-would-change-this).

## Method

[defaults.py](../perf/defaults.py) runs an echo server and a load generator
as separate processes. Each has two CPUs that are hyperthreads of one core.
Every variant uses two workers. The load generator is the same for all of
them. Each of 5 rounds visits all variants in rotating order, with a window
of 2 s. Connections are Unix sockets, except in one TCP scenario.

The [run](https://github.com/mkusaka/ritsu/actions/runs/52035150677) used
`ffb3bd26` and two ubuntu-24.04 hosts per group. All samples completed.

| File | Content |
| --- | --- |
| [defaults-summary.csv](../perf/defaults-summary.csv) | Median and quartiles per host |
| [defaults-pairs.csv](../perf/defaults-pairs.csv) | Candidate against current within each round |
| [defaults-memory.csv](../perf/defaults-memory.csv) | Heap bytes. Only one host, the other gave the same numbers |

### Limits

These were fixed before the run. A limit is broken if the median ratio is
beyond it and at least 4 of 5 rounds are worse, on both hosts.

| Scenario | Metric | Worse by at most |
| --- | --- | --- |
| Idle, also with timers far in the future | CPU time, voluntary switches | 1 ms, 20 switches |
| 1,000 periodic timers | CPU time, timer p99 | 10% |
| Fixed request rate | p99, p99.9, CPU per reply | 10% |
| Closed loop | Replies on the slowest connection | 10% |
| Busy worker | p99 of its own sockets | 25% |
| Busy or blocked worker | p99 of the other worker's sockets | 10% |
| Spawn and join, 0 and 1,024 byte captures | Time per task | 10%, any capture size |

A flip also needs a gain of 10% in most cells. For the driver this means p50
or CPU per reply. For the backend it means the time per spawned task.

### Quality of the data

| Check | Result |
| --- | --- |
| CPU model | Same on both hosts for skew (EPYC 9V74) and mixed (EPYC 9V45). Different for idle and tasks (EPYC 9V45 and 7763) and throughput (EPYC 9V45 and Xeon 6975P-C). Compare variants within a host only |
| CPU time taken by other guests | None reported in any sample |
| Spread between rounds, median quartile range over median | CPU per reply 1.5%, p50 2.1%, p99 3.5%, p99.9 11.9% |
| Noisy metrics | p99.9, timer p99 and spawns from outside a worker. In a tenth of the cells the quartile range of p99.9 and spawn time exceeds 88% |
| Agreement of hosts | The findings behind both decisions hold in 5 of 5 rounds on both hosts, unless noted |

The paced p99 of the embedded backend with the reactor thread is a case where
hosts disagree. It was 1.5 to 1.9 times that of mutex on one host and 0.7
times on the other. It is not used below.

**The harness disadvantaged the embedded backend.** Socket scenarios use a
capacity of 16,384 tasks per worker, to hold 5,000 connections. The cost of
going idle in this backend grows with capacity, see
[below](#embedded-backend). The spawn and memory results use the default
capacity of 1,024 and are not affected.

## Results

Each cell is the median on host 1 / host 2. Times are in µs. Ritsu columns
name the backend and who waits for sockets.

### Idle

With 0, 1,000 and 5,000 idle connections, and with 1,000 timers one hour
away, every variant used no CPU time and made no context switch in any window.
With 1,000 tasks that each sleep for 100 ms in a loop:

| Connections, metric | mutex, thread | mutex, worker | embedded, thread | embedded, worker | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0, CPU ms in 2 s | 13.7 / 24.7 | 12.2 / 22.6 | 24.6 / 42.8 | 23.5 / 44.1 | 8.9 / 14.2 |
| 5,000, CPU ms in 2 s | 11.8 / 25.9 | 11.8 / 21.7 | 22.1 / 47.0 | 21.4 / 49.6 | 8.9 / 13.9 |
| 0, timer p99 | 423 / 360 | 171 / 410 | 272 / 474 | 296 / 508 | 1,638 / 1,913 |
| 5,000, timer p99 | 119 / 313 | 177 / 361 | 275 / 504 | 170 / 596 | 1,657 / 1,935 |

### Throughput, 64 byte frames

| Connections, metric | mutex, thread | mutex, worker | embedded, thread | embedded, worker | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1, thousand replies/s | 46 / 128 | 79 / 154 | 31 / 27 | 20 / 15 | 76 / 163 |
| 64, thousand replies/s | 350 / 445 | 554 / 701 | 303 / 374 | 455 / 490 | 615 / 805 |
| 1,000, thousand replies/s | 402 / 630 | 549 / 727 | 346 / 463 | 474 / 550 | 618 / 805 |
| 5,000, thousand replies/s | 286 / 528 | 395 / 646 | 256 / 407 | 344 / 507 | 437 / 714 |
| 1,000, p99 | 6,322 / 3,428 | 2,212 / 1,559 | 7,824 / 5,847 | 2,556 / 1,978 | 2,147 / 1,452 |
| 5,000, p99 | 36,938 / 19,113 | 14,900 / 9,153 | 43,730 / 26,687 | 17,622 / 11,223 | 14,476 / 8,901 |
| 64 over TCP, thousand replies/s | 194 / 278 | 250 / 353 | 178 / 255 | 211 / 277 | 267 / 379 |

With 1,000 and 5,000 connections the worker driver has a higher p50 than the
reactor thread, by up to 14% here and 31% with 16 KiB frames. Its p99 is about
half or less. Throughput with 16 KiB frames shows the same order. All rows are
in the summary file.

### Fixed rate of 20,000 requests/s

| Connections, metric | mutex, thread | mutex, worker | embedded, thread | embedded, worker | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1,000, p50 | 32.4 / 49.8 | 21.8 / 34.4 | 50.0 / 66.2 | 121 / 80.1 | 27.6 / 43.4 |
| 1,000, p99 | 81.6 / 229 | 52.3 / 162 | 140 / 145 | 174 / 211 | 209 / 193 |
| 1,000, CPU per reply | 7.1 / 5.4 | 5.0 / 4.9 | 17.1 / 16.1 | 24.4 / 27.2 | 5.2 / 4.3 |
| 5,000, p99 | 93.2 / 225 | 70.8 / 157 | 172 / 156 | 196 / 221 | 80.7 / 206 |
| 5,000, CPU per reply | 8.4 / 5.8 | 6.6 / 5.3 | 20.0 / 18.9 | 25.1 / 28.7 | 6.2 / 4.8 |

### Mixed

Each request crosses to the other worker through channels and back, and arms
a timeout. 100 periodic timers run next to 10,000 requests/s.

| Connections, metric | mutex, thread | mutex, worker | embedded, thread | embedded, worker | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: |
| 64, p99 | 130 / 112 | 59.1 / 79.3 | 232 / 213 | 289 / 288 | 61.3 / 65.2 |
| 1,000, p99 | 171 / 118 | 220 / 73.5 | 435 / 210 | 317 / 284 | 74.1 / 55.7 |
| 1,000, CPU per reply | 14.5 / 13.6 | 12.1 / 11.7 | 45.7 / 44.0 | 75.7 / 70.0 | 9.2 / 7.5 |

### Skew

Busy means four tasks on worker 0 that compute for the given time and yield.
Blocked means one task there that blocks for 50 ms out of 100 ms. The load is
5,000 requests/s over 64 connections. Tokio can move tasks between workers, so
its two rows measure the same thing.

| Scenario, sockets | mutex, thread | mutex, worker | embedded, thread | embedded, worker | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: |
| Busy 100 µs, own p99 | 446 / 438 | **3,200 / 3,151** | 719 / 753 | 3,298 / 3,287 | 283 / 282 |
| Busy 1 ms, own p99 | 4,076 / 4,075 | **20,990 / 20,892** | 9,129 / 9,046 | 19,570 / 19,859 | 2,283 / 2,150 |
| Busy 100 µs, other p99 | 55.0 / 56.4 | 46.0 / 50.9 | 101 / 103 | 148 / 156 | 282 / 280 |
| Busy 1 ms, other p99 | 55.3 / 56.8 | 43.6 / 48.3 | 111 / 109 | 150 / 146 | 2,355 / 2,314 |
| Blocked, other p99 | 81.3 / 82.8 | 43.9 / 46.0 | 135 / 142 | 160 / 156 | 48,155 / 49,178 |

A blocked worker delays its own sockets by about 49 ms in every variant.

With all 1,000 connections on one worker, the worker driver raised throughput
from 161 / 165 to 256 / 261 thousand replies/s. Tokio spread the tasks and
reached 500 / 503.

### Spawn and join

Nanoseconds per task, for tasks spawned from a worker with the reactor
thread. The last three Ritsu columns are size limits.

| Capture, body | mutex | embedded, 0 | embedded, 512 | embedded, 2048 | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0 bytes, ready | 291 / 278 | 283 / 292 | 310 / 328 | 314 / 330 | 231 / 302 |
| 0 bytes, yields once | 340 / 333 | 361 / 376 | 390 / 416 | 395 / 417 | 224 / 288 |
| 1,024 bytes, ready | 468 / 564 | 594 / 788 | 626 / 830 | 640 / 869 | 413 / 595 |
| 1,024 bytes, yields once | 518 / 639 | 437 / 529 | 429 / 528 | 688 / 910 | 343 / 544 |

Spawning from another thread was 4 to 9 times faster with embedding for empty
captures and tasks that are ready at once, but single rounds in these cells
differ by up to a factor of ten or more. With 4,096 byte captures the time jumps between two levels, for
Tokio too. The allocator returning memory to the system is a possible cause.
That was not examined.

### Memory

| Bytes | mutex | embedded, 2048 | Tokio |
| --- | ---: | ---: | ---: |
| Idle runtime, two workers, capacity 1,024 | 2,464 | 238,880 | 27,026 |
| Suspended task, no capture | 209 | 136 | 128 |
| Suspended task, 1,024 byte capture | 1,202 | 1,160 | 1,152 |
| Kept by a leaked waker after the join, 1,024 byte capture | 84 | 1,160 | 1,152 |

## Limits applied

| Scenario | Worker driver on mutex | Embedded on the reactor thread |
| --- | --- | --- |
| Idle | Met | Met |
| Periodic timers | Met | Broken: CPU time 1.8 times |
| Fixed rate, p99 | Met | Broken with 1,000 mixed connections. Hosts disagree without channels |
| Fixed rate, p99.9 | Met, but noisy | Met, but noisy |
| Fixed rate, CPU per reply | Met: 0.70 to 0.94 times | Broken: 2.3 to 3.7 times |
| Closed loop, slowest connection | Met: 1.2 to 2.9 times as many replies | Broken in 7 of 9 cells |
| Busy worker, own p99 | **Broken: 7.3 and 5.1 times** | Broken: 1.6 and 2.2 times |
| Other worker, p99 | Met | Broken in both busy scenarios |
| Spawn | Not applicable | Broken: 1.3 to 1.5 times for 1,024 byte captures spawned from a worker |
| Gain in most cells | Yes, 23 of 24 | No, 2 of 8 spawn cells |

The spawn limit was broken at the default capacity. It alone rules out the
embedded backend, whatever the effect of the larger capacity elsewhere.

**Size limit.** The rule was to take the smallest limit within 5% of the
best. For spawns from a worker that is zero in all four rows above. The data
supports neither the provisional 2048 nor embedding as such. 2048 stays for users who opt in, because nothing
depends on it by default.

## What would change this

The results above contain none of these changes.

### Worker driver

Implemented after this run, with a clock read at every poll instead of an
average. See [the bound](driver.md#while-the-owner-is-busy). The text below
is the analysis from before. See the [repeat measurement](defaults-replay.md).

A worker looks at its queue after 32 polls, however long they take. With
polls of 100 µs an event waits up to 3.2 ms, which is the measured p99. With
polls of 1 ms the watchdog finds the worker stuck after two checks 10 ms
apart, which matches the 21 ms.

**Fix:** bound the time between looks as well as the count. The worker can
read the clock at each look and choose the next count from the average poll
time, between 1 and 32. Tokio adapts its interval for the global queue in the
same way. Short polls keep the count of 32, so their cost should not change.

**Expected effect:** with a target of about 100 µs both busy scenarios look
after each poll. An event then waits for at most one poll and the four queued
ones. That predicts a p99 near 0.5 ms and 5 ms, against limits of 0.55 and
5.1 ms. It may just miss them. An average also reacts late to the first long
polls after short ones. Reading the clock at every poll avoids that at some
cost. Measure both. The watchdog and [Loom models](driver.md#what-is-checked)
need a review, since the owner would look more often.

### Embedded backend

| Problem | Fix | Expected effect |
| --- | --- | --- |
| Before each sleep a worker reads one word for every seven seats, on every worker, even without work stealing. That is about 4,700 reads at a capacity of 16,384 and 300 at 1,024 | Keep a summary bitmap of lanes with work, and skip the scan of peers when stealing is off | CPU time at low load no longer grows with capacity |
| Seats are allocated at startup | Allocate lanes on demand | An idle runtime well below 239 KB |
| Spawning from a worker is slower at the default capacity | Unknown. Profile first | None claimed |

A local check supports the first row. One connection was echoed on a loaded
Mac, in 7 rotating rounds. Values are medians of p50 in µs.

| Capacity | mutex, thread | embedded, thread | mutex, worker | embedded, worker |
| ---: | ---: | ---: | ---: | ---: |
| 1,024 | 9.1 | 11.9 | 6.6 | 11.0 |
| 16,384 | 9.1 | 27.8 | 6.5 | 24.1 |

Mutex does not depend on capacity. Embedded does, and was still slower at
1,024. The next comparison should use the default capacity up to 1,000
connections.

#### Follow-up on macOS

The first two fixes are in. They were measured with interleaved processes on
an Apple silicon Mac at a load average above 300. Wall times were useless
there, so the table counts retired instructions and cycles of the whole
server process, kernel included. Cells are medians with quartiles.

| Server load | Unit | embedded, before | embedded, after | mutex |
| --- | --- | ---: | ---: | ---: |
| 1,000 timers of 100 ms, 3 s | million instructions | 309 [300-323] | 158 [151-167] | 156 [151-160] |
| Same | million cycles | 139 [131-143] | 92 [86-104] | 68 [65-71] |
| Mixed, 1,000 connections, 10,000/s | thousand instructions per reply | 221 [210-226] | 60 [60-61] | 61 [61-62] |
| Same | thousand cycles per reply | 88 [86-89] | 43 [42-43] | 43 [42-44] |
| Echo, 1,000 connections, 20,000/s | thousand instructions per reply | 69 [68-70] | 32 [31-32] | 32 [32-33] |
| Same | thousand cycles per reply | 31 [31-32] | 22 [21-23] | 22 [22-22] |

The timer case still takes a third more cycles for the same number of
instructions. The profile shows no hot spot outside the kernel, so the cause
is open. An idle runtime with two workers holds 17 KB instead of 239 KB.
Slots now count toward the tasks that use them: a suspended task without a
capture takes 421 bytes instead of 280.

**Spawning from a worker.** Reading all lanes was part of the cost. Without
it a spawn and join takes 500 to 800 fewer instructions, or 9 to 15%. It
also takes fewer than with mutex in every cell. The Linux result, slower than
mutex for 1,024 byte captures, does not reproduce here. The counts were about
equal even before the change, so any remaining cause is unknown. Allocation
does not explain it. Embedded allocates less often, both free one block per
task on another thread, and the peaks differ by up to 17%.

**Size limit.** Embedding saves no allocation once a worker is warm. Each slot
already reuses its separate signal, and both layouts made the same number of
allocations. Embedding adds 40 bytes, two shared reference counts and one
initialization per task. With a limit of 2048 a task took 140 to 240 more
instructions than with 0 in all eight cells, inside and outside of a worker,
and a leaked waker keeps the whole task. The proposed limit is 0, which is
`AtomicSlots`.

None of this replaces the Linux run. The limits above have to be applied
again before the default can change.

## What stays unproved

- More than two workers, more than one core for the server, and other
  kernels. Physical networks, where wakeups are rarer and latency is higher.
- Sockets split between workers, which fall back to the reactor thread.
- macOS. Its default would change too, and no quiet machine was available.
- The embedded socket results at the default capacity on Linux.
- p99.9 at 5,000 requests/s rests on about 10 samples per round.
- Idle cost was measured for 2 s after one second of rest. Rare wakeups
  over minutes would not show.
- Memory of the kernel, such as one epoll instance per worker.
- Full worker driver refinement remains open. See [its checks](driver.md#what-is-checked).
