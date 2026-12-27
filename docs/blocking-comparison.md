# Blocking worker and shutdown comparison

[Two Linux jobs](https://github.com/mkusaka/ritsu/actions/runs/52088714546)
compared 8366206c (A) and 021bede1 (B). B includes guarded job inputs,
the direct dispatch contract and per-poll owner checks, alongside other
changes. Each job checked identical benchmark sources and Cargo.lock,
built in separate directories with stable rustc 1.100.1 (20ddd0171),
and ran on a four-vCPU Xeon Platinum 8573C runner. The process orders
were ABBA and BAAB. Both used the system allocator with stats_alloc
and the same Ritsu local executor within a revision.

## Warm single-job offloads

[Raw rounds](../perf/blocking-warm-021bede1.csv) include round zero.
Discard it in each process, leaving 36 rounds per engine and revision.
Each round sends 2,048 sequential jobs, rotating the engine order.
The latency columns show medians of the [benchmark](../perf/src/bin/blocking.rs)
round p50 and p99 values. The range covers the four process medians.

| Engine | A p50, µs | B p50, µs | B median range, µs | A p99, µs | B p99, µs | B allocations per job | B bytes per job |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Ritsu | 26.94 | 26.11 | 25.82–27.59 | 39.63 | 38.70 | 2 | 64 |
| Tokio | 27.07 | 26.17 | 25.86–26.89 | 43.04 | 39.50 | 1 | 256 |
| smol | 26.80 | 26.16 | 25.35–27.04 | 43.78 | 43.41 | 1 | 56 |

## Cold one-job lifecycle

[Cold samples](../perf/blocking-cold-021bede1.csv) cover creation,
submission, awaiting one result and shutdown. The [benchmark](../perf/src/bin/pool_shutdown.rs)
omits its first iteration, leaving 400 observations per engine and revision.
The drain variant also awaits the worker group before joining. Tokio
creates and drops a current-thread runtime. The p99 uses nearest rank.

| Engine | A p50, µs | B p50, µs | B median range, µs | A p99, µs | B p99, µs | B allocations | B bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Ritsu | 75.91 | 78.04 | 75.17–82.27 | 137.45 | 124.14 | 13 | 822 |
| Ritsu with drain | 75.92 | 79.26 | 76.10–83.60 | 137.62 | 137.09 | 14 | 1,190 |
| Tokio | 78.43 | 80.40 | 77.98–85.42 | 150.08 | 147.87 | 17 | 3,355 |

The median allocation counts and bytes were unchanged across revisions.
All three warm medians moved together. Cold Ritsu medians rose 2.8%
and 4.4% respectively while Tokio rose 2.5%. The ranges overlap.
The four runs per revision share two machines, so they cannot resolve
small changes or establish a speedup. This benchmark uses submit, not
the waiting admission path. The next experiment isolates cancellation before admission.
Repeat both experiments on a pinned host before drawing deployment conclusions.

Run `python3 perf/blocking_report.py` to check coverage and reproduce
the summary in nanoseconds. Allocation counts include the measured
process activity during each region.

## Cancelling a job before admission

The [probe](../perf/src/bin/blocking_cancel.rs) occupies a single worker
and fills its one waiting slot. It cancels another closure before polling,
after enrollment or after one observer refresh. Each round times 4,096
captures including an Arc clone and drop. Every round checks the captured
owner count. After shutdown the worker must have run both admitted jobs
and none of the cancelled jobs. The two runs used separate release builds,
a shared locked dependency list and the same benchmark source within
each job. The two A/B comparisons use different runners.

| A to B | Runner and order | Before poll | Registered | Refreshed |
| --- | --- | ---: | ---: | ---: |
| [8366206c to 8df7548c](https://github.com/mkusaka/ritsu/actions/runs/52089075683) | Xeon 8573C, BAAB | 37 → 49 | 227 → 227 | 254 → 256 |
| Same | Xeon 6973P-C, ABBA | 30 → 40 | 179 → 179 | 200 → 200.5 |
| [c93ed0cc to 735e2f6a](https://github.com/mkusaka/ritsu/actions/runs/52089309060) | Xeon 6975P-C, BAAB | 42 → 33 | 175.5 → 173.5 | 199 → 196 |
| Same | EPYC 7763, ABBA | 50 → 30 | 140 → 140 | 181 → 161 |

Values are medians of 18 round p50s per side, in nanoseconds. The first
comparison includes the change to guard an unpolled job and unrelated
changes. The second isolates the guard optimization. Ordinary field drop
propagates the first panic. During unwinding the guard still isolates a
secondary panic. With only two processes per revision per runner, timer
cost and scheduling noise matter at this scale.

The future occupied 176 bytes on each runner. Unpolled jobs made no heap
allocation. The first registration round incurred one additional 368-byte
allocation per process. Subsequent rounds averaged one allocation of 56
bytes per polled job. The [raw data](../perf/blocking-cancel.csv) include
all warmups and p99s. The report checks warmup costs separately.

## Shared worker isolation

One general worker starts a 25 ms sleep after a synchronous rendezvous.
The caller measures metadata on the temporary directory, then joins the
worker. Idle rounds omit the sleeper. The [probe](../perf/src/bin/class_pressure.rs)
rotates the order of four configurations and checks the returned file type.
Each host contributed 40 rounds after round zero, using stable Rust 1.100.1
and the release profile. Times are nearest-rank p50 / p95 in microseconds.

| Probe | Idle 8370C | Occupied 8370C | Idle 8573C | Occupied 8573C | Median allocations / bytes under load |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ritsu general closure, cap 1 | 49 / 79 | 25106 / 25218 | 53 / 205 | 25138 / 25268 | 2 / 248 |
| Ritsu shared file service, separate queue | 46 / 71 | 31 / 40 | 49 / 195 | 32 / 51 | 3 / 252 |
| Tokio spawn_blocking, cap 1 | 50 / 77 | 25110 / 25250 | 53 / 88 | 25152 / 25279 | 1 / 384 |
| Tokio spawn_blocking, cap 2 | 44 / 73 | 33 / 43 | 51 / 155 | 37 / 72 | 1 / 384 |

The one-worker controls serialize the probe behind the sleeper. Both
two-active-worker cases avoid that delay. Only Ritsu's shared file case
reserves separate capacity by class. The Tokio probes use std::fs::metadata
inside spawn_blocking. This comparison does not measure Tokio's filesystem
API or equal total configured limits. The direct Ritsu closure omits the
file service's path copy. Counts cover the process during the probe, so
concurrent cleanup can affect them. Do not infer a general throughput win
or an optimal cap from a single outstanding operation.

- [8370C samples](../perf/class-pressure-b1964809.csv) from
  [the first job](https://github.com/mkusaka/ritsu/actions/runs/52097592919/job/161090764779).
  Its final formatting check failed after collection.
- [8573C samples](../perf/class-pressure-58be3240.csv) from
  [the formatted rerun](https://github.com/mkusaka/ritsu/actions/runs/52097787862/job/161091394386).
  Run `python3 perf/class_pressure.py` to recompute both tables of quantiles.
