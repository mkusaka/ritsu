# Default I/O driver and worker backend

The [1,000-connection experiments](polling.md) compare busy polling intervals and socket waiters.

**Current defaults.** Workers wait for their own sockets and fire their own
timers, on the mutex inbox backend. The owner chose the worker driver on
2026-12-27, after [two complete runs without a broken limit](#two-runs-with-plain-sleeps-for-workers-without-sockets).
With 1,000 connections that are always busy, against the reactor thread:

| Metric | Change, lowest to highest of 8 cells |
| --- | ---: |
| Replies per second | +10% to +44% |
| p99 | -68% to -30% |
| p50 | -3% to +29% |

**The median reply is often slower under this load.** The rule has no limit for
it. Replies per second reach 80 to 97% of Tokio. The sections below are the
record of each run and say what its rule decided then.
To go back for one runtime:

```rust
use ritsu::{io::IoDriver, Runtime};

let runtime = Runtime::builder()
    .io_driver(IoDriver::ReactorThread)
    .build()?;
```

> Two runs with time-bounded polling clear the busy-worker limit. The
> [replay](defaults-replay.md) misses the periodic timer limit, the
> [other run](#second-run-of-the-worker-driver) meets it. Both defaults remained
> unchanged at that point.

The first evaluation, measured on 2026-12-27, changed neither default.

| Question | Candidate | Decision | Reason |
| --- | --- | --- | --- |
| Who waits for sockets | `IoDriver::Worker` | Keep the reactor thread | First run: p99 of sockets on a worker with CPU-bound tasks rose 5 to 7 times. This is fixed. Now timer p99 rises by more than 10% when no sockets are open, see [the timer limit](#the-timer-limit) |
| Worker backend | `Embedded` with a size limit | Keep `Mutex` | More CPU, longer tails and slower spawns from a worker |

The sections from [Method](#method) on describe the first run, from before the
time bound.

## Second run of the worker driver

The [run](https://github.com/mkusaka/ritsu/actions/runs/52040750846) used
`0475dedf` with the same scenarios, limits, rounds and number of hosts. All
samples completed. It judges only the driver with the mutex backend. The files
are [defaults-bound-summary.csv](../perf/defaults-bound-summary.csv) and
[defaults-bound-pairs.csv](../perf/defaults-bound-pairs.csv).

The two hosts of each group had different CPU models: Xeon 6975P-C and EPYC
7763 for idle and throughput, Xeon 6973P-C and EPYC 9V45 for skew, Xeon 8573C
and 6975P-C for mixed, Xeon 6975P-C and EPYC 9V74 for tasks. Other guests took
at most 0.13% of the CPU time in any sample.

Two runs repeated the comparison after the
[time bound](driver.md#while-the-owner-is-busy). This one met every limit. The
[replay](defaults-replay.md) broke one: timer p99 with 1,000 periodic timers
and no connections. A limit that one complete run breaks counts as broken, so
**the reactor thread stays the default**.

### The timer limit

Each entry is the median of the paired ratios, worker to reactor thread, and
the number of rounds of 5 that were worse. The limit is 1.10 for p99.

| Run, host | Timer p50 | Timer p99 | CPU time |
| --- | --- | --- | --- |
| This run, Xeon 6975P-C | 1.06, 5 | **1.45, 4** | 1.07, 4 |
| This run, EPYC 7763 | 1.04, 4 | 0.82, 1 | 1.09, 4 |
| Replay, EPYC 9V45 | 1.04, 4 | **1.28, 4** | 1.14, 5 |
| Replay, Xeon 8573C | 1.08, 4 | **1.19, 4** | 1.04, 4 |

Three of four hosts are over. p99 of a single round is noisy, but p50 and CPU
time are also worse on all four. With 5,000 connections
the limit held in both runs.

**Likely cause: looks at the queue during a burst.** The timers expire
together, so each worker has about 500 ready tasks. After every 32 turns
or 50 µs it makes a system call to look for socket events, although it has no
sockets. The table shows variants of the server on a loaded Mac, in 9 rotating
rounds of about 4 s. It counts the whole process. Cells are medians with
quartiles.

| Server | Million instructions | Million cycles |
| --- | ---: | ---: |
| Reactor thread | 192 [189-193] | 84 [82-89] |
| Worker | 214 [207-218] | 106 [103-110] |
| Worker, no clock read after a turn | 204 [198-209] | 105 [102-107] |
| Worker, neither clock reads nor looks between turns | 186 [185-202] | 89 [86-97] |
| Worker, reactor thread not woken as watchdog | 211 [205-212] | 103 [98-105] |

The looks account for most of the difference, the clock and the watchdog for
little. p99 agreed in direction, but it is not reliable under that load. The
same test on Linux is missing.

**Fix, implemented after both runs:** a worker without registered sockets
skips the look and the clock read. That alone would not repair this cell,
because the server keeps a listener on worker 0. With sockets a worker
therefore looks by time only, once every 50 µs, and no longer after every 32
short turns. See [the driver](driver.md#while-the-owner-is-busy).

These are counts of the whole process on the same loaded Mac, with quartiles.
Timers show 15 rotating rounds of 4 s, in thousands per expired timer. Spawns
show 9 rounds of all cells of defaults_spawn, in millions.

| Load | Unit | Reactor thread | Worker, before | Worker, now |
| --- | --- | ---: | ---: | ---: |
| 1,000 timers, no connection | instructions | 5.81 [5.55-5.97] | 6.25 [6.23-6.37] | 5.81 [5.73-6.12] |
| Same | cycles | 2.36 [2.27-2.57] | 2.85 [2.71-3.06] | 2.46 [2.35-2.73] |
| 1,000 timers, 8 idle connections | instructions | 5.87 [5.63-6.04] | 6.37 [6.26-6.52] | 6.19 [6.03-6.37] |
| Same | cycles | 2.64 [2.39-2.86] | 3.13 [3.04-3.34] | 2.93 [2.81-3.09] |
| Spawn and join | instructions | 3,513 [3,473-3,570] | 4,304 [4,264-4,345] | 3,535 [3,392-3,628] |
| Same | cycles | 1,439 [1,425-1,485] | 1,993 [1,952-2,042] | 1,477 [1,389-1,522] |

The Linux comparison has not been repeated, so the limit still counts as
broken.

### Limits applied in this run

Ratios are worker to reactor thread, host 1 / host 2. As before, a limit is
broken only if both hosts exceed it in at least 4 of 5 rounds.

| Scenario | Metric | Ratio | Limit | Result |
| --- | --- | --- | --- | --- |
| Idle, also with far timers | CPU time, switches | Both zero | 1 ms, 20 | Met |
| 1,000 periodic timers, 0 and 5,000 connections | CPU time | 1.07 / 1.09, 1.03 / 0.92 | 1.10 | Met |
| | Timer p99 | 1.45 / 0.82, 1.08 / 0.87 | 1.10 | Met. One host over |
| Fixed rate, 5 cells | p99 | 0.50 to 0.86 | 1.10 | Met |
| | p99.9 | 0.29 to 0.88 | 1.10 | Met |
| | CPU per reply without channels | 0.69 to 0.91 | 1.10 | Met |
| | CPU per reply, mixed | 1.13 / 1.00, 1.12 / 0.96 | 1.10 | Met. One host over |
| Closed loop, 9 cells | Replies on the slowest connection | 1.06 to 3.41 | 0.90 | Met |
| Busy worker, polls of 100 µs and 1 ms | p99 of its own sockets | 0.97 / 0.99, 1.00 / 1.00 | 1.25 | Met |
| Busy or blocked worker | p99 of the other worker's sockets | 0.57 to 0.98 | 1.10 | Met |
| Gain of 10% in p50 or CPU per reply | Cells | 23 of 24 | Most | Met |

### Main numbers

Medians, host 1 / host 2. Times are in µs.

| Scenario, metric | Reactor thread | Worker | Tokio |
| --- | ---: | ---: | ---: |
| 1,000 connections, thousand replies/s | 629 / 292 | 695 / 404 | 842 / 459 |
| 1,000 connections, p99 | 3,547 / 8,903 | 1,565 / 3,056 | 1,373 / 2,555 |
| 5,000 connections, p99 | 16,449 / 37,492 | 8,639 / 15,688 | 7,919 / 15,034 |
| 20,000 requests/s, 1,000 connections, p99 | 204 / 140 | 164 / 71.4 | 186 / 91.5 |
| 20,000 requests/s, 1,000 connections, CPU per reply | 4.8 / 10.4 | 4.4 / 7.1 | 3.9 / 7.0 |
| Mixed, 1,000 connections, p99 | 226 / 190 | 187 / 126 | 107 / 161 |
| Mixed, 1,000 connections, CPU per reply | 17.9 / 11.0 | 20.2 / 10.7 | 12.5 / 8.0 |
| Busy 100 µs, own p99 | 446 / 421 | 432 / 416 | 293 / 266 |
| Busy 1 ms, own p99 | 4,079 / 4,053 | 4,088 / 4,058 | 3,035 / 2,437 |
| Periodic timers, no connections, CPU ms in 2 s | 13.9 / 24.4 | 14.8 / 28.2 | 11.1 / 15.9 |

### Costs of the worker driver

- **Spawning.** A task spawned and joined from a worker takes longer in most
  cells: 5 to 10% on one host and 16 to 28% on the other for captures of 0 and
  1,024 bytes, or 26 to 106 ns. In the first run this was at most 5%. On a
  Mac, looks and clock reads without any socket explain it, see the counts
  above. They are gone now. The spawn limit was set for the
  backend and not for the driver. Applied here it would be broken by one noisy
  cell, 4,096 bytes spawned from outside that yield once, at 1.15 / 1.42.
- **Mixed load.** On the Xeon 8573C the worker driver used 12 to 13% more CPU
  per reply in all rounds. The other host of this run and both hosts of the first
  run showed less or the same.
- **p50 under full load.** With 1,000 and 5,000 connections it rises by up to
  28% while p99 falls by half or more.
- **Descriptors and threads.** Every worker has an epoll instance and an
  eventfd on Linux, or a kqueue on macOS. The reactor thread starts with the
  runtime and not with the first socket, and `shutdown_idle_reactor` returns
  false until the runtime is dropped.
- **block_on.** Each call of `Runtime::block_on` sets up its own queue. On a
  loaded Mac an empty call took 1.6 to 4.2 µs in place of 0.2 µs.
- **Experimental backends.** They would inherit the default. `Embedded` with
  the worker driver again used 12 to 33%
  more CPU per reply at a fixed rate in most cells.

### LocalExecutor

`LocalExecutor::new` should keep the reactor thread even if runtimes change:

- It is often created for one call. Each one would open descriptors and start
  the reactor thread, even if it never uses a socket.
- `LocalExecutor::tick` does not wait for sockets, so a program that drives its
  executor that way would gain nothing.
- The comparison has no scenario with a plain local executor. Older runs with
  [one connection](driver.md#competition-on-fixed-endpoints) and
  [128 sockets](driver.md#128-live-sockets-on-linux) favor the worker driver,
  but they do not cover idle cost or timers.

`Runtime::block_on` follows its runtime already. For `#[ritsu::main]`, which runs on a
local executor, a measurement like this one could justify a change.

## Two runs with plain sleeps for workers without sockets

Runs [52068462668](https://github.com/mkusaka/ritsu/actions/runs/52068462668) and
[52068478307](https://github.com/mkusaka/ritsu/actions/runs/52068478307) measured
8206fc20, where a worker without sockets and timers sleeps on a condition variable.
**No limit broke in either run**, spawn included. p50 or CPU per reply improved by
at least 10% on both hosts in 15 of 16 and 13 of 16 cells of the paced loads.

Three cells were over the limit on one host only, which the rule does not count:

| Run | Cell | Metric | Host 1 | Host 2 |
| --- | --- | --- | ---: | ---: |
| first | mixed-paced 900 | p99.9 | 0.242x | 1.510x |
| second | block-50ms | p99 of the other worker | 0.522x | 1.183x, worse in 5 of 5 rounds |
| second | spawn 4096 outside yield | time per task | 0.999x | 1.243x |

The judge still prints that the candidate does not meet the rule. Its gain rule
counts spawn cells and belongs to the backend question. The driver question uses
the gain in p50 or CPU per reply.

The driver can become the default. A reported gap at shutdown is examined and fixed
first: a task may be polled after shutdown has given up on its worker.

## Two runs with timers owned by the worker

Runs [52063302043](https://github.com/mkusaka/ritsu/actions/runs/52063302043) and
[52063319097](https://github.com/mkusaka/ritsu/actions/runs/52063319097) measured
74fd1ed3, where a worker fires its own timers. The timer limit that broke before
now holds with room: beside 5,000 idle connections timer p99 is 0.63 to 1.04 times
the reactor thread, and CPU time 0.84 to 0.97 times. Every limit for sockets,
timers, idle and busy workers held on both hosts in both runs. p50 or CPU per
reply improved by at least 10% in 55 of 56 cells.

One spawn cell broke in each run, both for tasks submitted from outside the
runtime: a ready task with a 4 KiB capture (1.16 times on both hosts) in the first
and a yielding task without capture (1.31 and 1.12) in the second. The spawn limit
was written for the choice of a backend, not of a driver. The judge applies it to
both. These cells are noisy, and no cell broke twice. Still, a submission from
outside may have to interrupt a worker that sleeps in the kernel queue, so the cost
can be real. **The default stays until that is understood.**

### What a submission from outside costs

Counted per task on a loaded Apple silicon Mac, for the whole process. Batches
have 256 tasks as in defaults_spawn, medians of 7 rounds. With batches of one
task, 9 rounds, almost every submission and every result meets a sleeper.

| Cell | Driver | Sleeps | Interrupts of a queue | System calls | Switches | Thousand instructions | Thousand cycles |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ready, no capture | reactor thread | 0.047 | 0 | 0.13 | 0.09 | 6.3 | 2.5 |
| | worker, before | 0.017 | 0.017 | 0.05 | 0.03 | 5.2 | 1.9 |
| | worker, now | 0.032 | 0 | 0.12 | 0.06 | 5.8 | 2.6 |
| One yield, no capture | reactor thread | 0.025 | 0 | 0.09 | 0.05 | 6.6 | 2.4 |
| | worker, before | 0.020 | 0.020 | 0.06 | 0.03 | 6.3 | 2.0 |
| | worker, now | 0.019 | 0 | 0.06 | 0.03 | 6.4 | 2.1 |
| Ready, 4 KiB capture | reactor thread | 0.019 | 0 | 0.10 | 0.05 | 7.8 | 3.4 |
| | worker, before | 0.026 | 0.026 | 0.13 | 0.07 | 8.1 | 3.8 |
| | worker, now | 0.026 | 0 | 0.16 | 0.08 | 8.4 | 4.0 |
| Batches of one | reactor thread | 1.69 | 0 | 3.4 | 2.0 | 34.8 | 15.9 |
| | worker, before | 1.78 | 1.78 | 3.6 | 2.0 | 36.5 | 16.2 |
| | worker, now | 1.80 | 0 | 3.6 | 2.0 | 36.1 | 16.2 |

- **No redundant signals.** There was one interrupt per sleep, no sleep that
  ended without its signal and no notification that met an awake owner and cost
  a system call. Nobody reads the eventfd, and without timers nothing sets the
  timerfd.
- **What was left is the kind of signal.** These workers have no sockets and no
  timers, yet they slept in their queue. They now sleep on a condition variable
  as with the reactor thread, see [parking](driver.md#parking).
- **macOS shows no gain.** A wake through kqueue costs about the same there: the
  batches of one differ by 1 to 5% in instructions and 2% in cycles. The other
  cells vary more between rounds than between drivers. Whether the slower cells
  on Linux came from the eventfd is therefore a guess until the next run.
- A worker with a socket or timer still needs the interrupt. So does the Tokio
  worker that holds its driver, which also writes to an eventfd.

## Two runs after skipping unneeded looks

Runs [52050603833](https://github.com/mkusaka/ritsu/actions/runs/52050603833) and
[52050617145](https://github.com/mkusaka/ritsu/actions/runs/52050617145) repeated
the whole evaluation on 7775e2d8 at the same time. The rule agreed beforehand was
that every limit has to hold in both. The second run met all of them, and the
first broke one, so **the reactor thread stays the default**.

The broken limit is timer p99 with 1,000 periodic timers beside 5,000 idle
connections. Medians in microseconds:

| Run, host | Reactor thread | Worker | Tokio |
| --- | ---: | ---: | ---: |
| first, 1 | 221 | 277 | 2,061 |
| first, 2 | 360 | 457 | 2,143 |
| second, 1 | 274 | 328 | 1,919 |
| second, 2 | 237 | 304 | 2,098 |

The delay is 54 to 97 µs on every host. With 1,000 active connections the same
runs show 12 to 41% more replies per second and 57 to 66% lower p99. Whether that
trade is worth breaking the limit is a decision for the owner, not a result of
the rule. Timers still fire from their own thread and have to interrupt the
sleeping worker. Letting the worker sleep until its next deadline would remove
that step.

### Workers that fire their own timers

Implemented after these runs, see [the driver](driver.md#timers). It has not
been measured on Linux, so the decision above stands. Run the whole evaluation
again with the variants `mutex-thread,mutex-worker,tokio`.

The counts below are from an Apple silicon Mac at a load average near 350. They
cover the whole server process for a window of 4 s after a rest of 1 s, in 9
rotating rounds. Cells are medians with quartiles, in thousands per expired
timer. Timer p50 is wall time under that load and only shows a direction.

| 1,000 timers and | Unit | Reactor thread | Worker, before | Worker, now | Tokio |
| --- | --- | ---: | ---: | ---: | ---: |
| No connection | instructions | 4.52 [4.41-4.59] | 4.57 [4.56-4.68] | 4.43 [4.39-4.44] | 2.40 [2.38-2.42] |
| Same | cycles | 1.57 [1.49-1.66] | 1.87 [1.83-1.95] | 1.89 [1.83-1.97] | 1.90 [1.73-1.93] |
| Same | p50, ms | 8.5 | 7.4 | 2.6 | 3.3 |
| 8 idle connections | instructions | 4.50 [4.44-4.68] | 4.81 [4.78-4.82] | 4.51 [4.48-4.57] | 2.40 [2.38-2.43] |
| Same | cycles | 1.67 [1.53-1.72] | 1.95 [1.86-2.05] | 2.05 [1.96-2.13] | 1.89 [1.73-2.04] |
| Same | p50, ms | 8.8 | 7.4 | 2.5 | 3.2 |
| 5,000 idle connections | instructions | 4.59 [4.49-4.64] | 4.89 [4.81-4.96] | 4.67 [4.61-4.68] | 2.44 [2.40-2.49] |
| Same | cycles | 1.63 [1.57-1.73] | 2.13 [2.01-2.19] | 2.36 [2.28-2.47] | 2.11 [2.01-2.19] |
| Same | p50, ms | 8.3 | 7.4 | 2.2 | 3.0 |

- Instructions fell by 3 to 6% against the worker driver before, to within 2%
  of the reactor thread.
- **Cycles did not fall.** They are 20 to 45% above the reactor thread, and with
  5,000 connections 11% above the worker driver before. The cause is open. CPU
  time with periodic timers has a limit of 10%, so watch it in the Linux run.
- Sockets without timers, 1,000 connections at 20,000 requests/s: no difference
  is resolved. The new driver took more instructions per reply than the old one
  in two series and fewer in a third, which ran each binary twice. The quartile
  ranges overlap in all three.

## Atomic slots against the mutex inbox

[Run 52047206411](https://github.com/mkusaka/ritsu/actions/runs/52047206411) on
78c75718 compared the reworked atomic backend without embedding to the default,
at the default capacity, with the limits of the first run. Both used the
reactor thread. Six limits broke on both hosts, and two of eight cells showed
the required gain. **The mutex inbox stays the default.**

| Broken limit | Mutex, hosts 1 / 2 | Atomic slots | Tokio |
| --- | ---: | ---: | ---: |
| Sockets of a worker busy with 100 µs polls, p99 µs | 426 / 426 | 717 / 768 | 270 / 265 |
| Same with 1 ms polls | 4,062 / 4,049 | 9,080 / 9,051 | 3,028 / 3,022 |
| Spawn from outside, 4 KiB capture, ns per task | 818 / 1,597 | 2,190 / 7,750 | 1,762 / 4,526 |
| Same, one yield | 840 / 1,080 | 2,157 / 7,464 | 1,759 / 4,432 |
| Spawn from a worker, 4 KiB capture | 553 / 919 | 659 / 1,222 | 995 / 2,570 |
| CPU with 1,000 timers and 5,000 idle connections | 1 | 1.125 / 1.109 times | |

Small captures spawned from a worker were up to 22% faster, which is its only
clear gain. The cause of the slow large captures was not studied. A ready task
of this backend waits behind more busy turns than one of the mutex inbox, as
the turn counts of the [driver](driver.md) work had already shown.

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
is the analysis from before. See the
[later runs](#second-run-of-the-worker-driver).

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
