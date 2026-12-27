# Worker polling replay

Keep the reactor thread and Mutex. The busy-worker regression no longer
appears. With no sockets and 1,000 periodic timers, the worker driver
misses the [10% timer limit](defaults.md#limits) on both machines.
The embedded backend, deleted since, cost more CPU under timer and mixed loads.

[Run 52043021369](https://github.com/mkusaka/ritsu/actions/runs/52043021369)
used 58911b1a on Ubuntu 24.04 with rustc 1.100.1 (20ddd0171), locked
release binaries, two workers and five rotating rounds. The server ran
on CPUs 0 and 1 and its client on 2 and 3. Socket warmup was 500 ms
(1 s for idle), followed by 2 s of measurement. All ten jobs succeeded.
No socket sample reported stolen CPU time. Hosts are local to a group.

| Group | Host 1 | Host 2 |
| --- | --- | --- |
| Idle | EPYC 9V45 | Xeon Platinum 8573C |
| Throughput | EPYC 7763 | Xeon Platinum 8573C |
| Skew | EPYC 7763 | EPYC 7763 |
| Mixed | EPYC 9V74 | EPYC 9V74 |
| Tasks | EPYC 9V74 | Xeon 6973P-C |

## Driver decisions

Both columns use Mutex. Each entry gives host 1 / host 2. Ratios are
medians of same-round worker divided by thread, not ratios of medians.
For latency, smaller is better.

| Scenario and metric | Thread | Worker | Paired ratio |
| --- | ---: | ---: | ---: |
| Busy 100 µs, owner p99 µs | 441 / 451.4 | 428.4 / 426.8 | 0.969 / 0.949 |
| Busy 1 ms, owner p99 µs | 4083.6 / 4086.4 | 4084.6 / 4083.5 | 1.000 / 0.999 |
| No connections, periodic timer p99 µs | 251 / 290 | 328 / 344 | 1.283 / 1.186 |

The timer result was worse in four of five rounds on each host. The
ratio ranges were 0.842–2.121 and 0.957–1.847. At 5,000 connections the
same test stayed inside the gate (1.033 / 0.882). With no periodic
work, CPU time and voluntary switches were zero throughout. Investigate
the cost of waking an owner and its watchdog separately before changing
the threshold or default. The runs use different hosts and revisions
from the original study and do not isolate the effect of the clock read.

The worker driver gained at least 10% in 72 of 92 paired host/metric
cells for p50 and CPU per reply across non-idle socket scenarios.
At 1,000 connections with 64-byte frames in closed loop, median replies
per second were 273,588 / 422,126 with the thread, 391,790 / 494,448 with
the worker, and 451,748 / 580,475 with Tokio. On the second host p50
rose 12.2% despite higher throughput.

## Backend decisions

With the thread, embedded used 1.803 / 2.084 times the CPU of Mutex
in the zero-connection periodic timer scenario. At 64 mixed connections
and 10,000 requests/s it used 3.674 / 3.593 times the CPU per reply.
All four ratios were worse in every round. The socket capacity remains
16,384. At a limit of 2,048 the embedded backend gained at least 10%
in only six of 24 spawn host/size/place/body cells across all sizes.
These results do not establish the cost of a smaller socket capacity.

## Evidence

- Raw [socket](../perf/defaults-sockets-58911b1a.csv),
  [spawn](../perf/defaults-spawn-58911b1a.csv) and
  [memory](../perf/defaults-memory-58911b1a.csv) records include both hosts.
- [Quartiles](../perf/defaults-summary-58911b1a.csv) and
  [paired ranges](../perf/defaults-pairs-58911b1a.csv) retain the original
  comparison columns. All-zero cells are omitted by the harness. Check
  raw samples for idle zeros. Use [defaults.py](../perf/defaults.py)
  for the five workload groups and [the workflow](../.github/workflows/defaults.yml)
  for build and descriptor limits.
