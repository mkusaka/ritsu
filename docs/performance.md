# Performance measurements

Run `CPU=0 bash scripts/bench.sh > samples.csv` from the workspace root on Linux with taskset. Choose an allowed CPU. The [comparison workspace](../perf/Cargo.toml) isolates dependencies and uses official release builds. The [worker probes](stress.md) cover remote wakes, cancellation and load skew separately.

## Method

Linux x86_64, AMD EPYC 9V74, logical CPU 0, Rust 1.101.0. One owner per engine, 128 sequential batches of 128 tasks per sample. The driver rotates engine order and discards one warmup per engine per workload. It collects ten samples each. Each batch spawns all tasks before collecting every result in order. Ready returns an integer immediately. Yield records an Instant before waking itself, returns Pending once and records the time at its next poll. This measures queue delay under a batch of runnable peers. A zero in the ready percentile columns means no wake was sampled.

All engines share the stats_alloc system allocator wrapper. Counts include harness allocations inside the timed interval and exclude reallocations. Global instrumentation and timestamp reads affect the results. Tokio uses a current-thread runtime and LocalSet. Smol uses LocalExecutor. Async-task is a task primitive driven by a minimal mutex FIFO. It drains the queue before collecting handles and omits parking. These are workload comparisons, not feature-equivalent systems.

## Results

Medians across ten samples in [park.csv](../perf/park.csv). Throughput is millions of tasks per second. Allocations are per 16,384-task sample. Latencies are medians of per-sample nearest-rank percentiles in microseconds.

| Engine | Ready M/s | Ready allocs | Yield M/s | Yield allocs | p50 | p99 | p99.9 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Ritsu | 5.54 | 49,280 | 3.49 | 49,280 | 11.56 | 31.80 | 77.42 |
| smol | 9.30 | 17,296 | 4.70 | 17,825 | 8.09 | 23.12 | 48.40 |
| Tokio | 6.77 | 16,512 | 4.38 | 16,512 | 9.98 | 23.62 | 48.68 |
| async-task | 14.30 | 16,512 | 6.90 | 16,512 | 6.05 | 18.35 | 27.19 |

Ritsu's [hash registry](../perf/baseline.csv) measured 3.05 M/s ready and 1.93 M/s yield. [Recycled slots](../perf/slots.csv) measured 3.12 and 2.01 M/s. Testing the parked flag before signalling produced the final row for Ritsu above. The p99.9 yield result worsened from 41.00 to 77.42 microseconds across these runs. The shared host and varying tails across engines preclude causal claims about tail regressions. Retain the raw samples and repeat on dedicated hardware before choosing thresholds.

The [post-change worker samples](../perf/stress.csv) use the same procedure as the earlier worker probes. Deliberately pinning all work to one owner increases completion time. These tasks require that owner, so this does not establish the benefit of stealing movable work.
