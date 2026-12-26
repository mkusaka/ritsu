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

## Owner-local reuse and direct worker admission

The [recycler run](../perf/recycler.csv) uses the same harness and CPU mask.
It follows the parked-flag run above. Each number is a median over ten samples.
Throughput is in millions of tasks per second. Yield percentiles are in microseconds.

| Engine | Ready M/s | Ready allocs | Yield M/s | Yield allocs | p50 | p99 | p99.9 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Ritsu | 7.73 | 16,512 | 4.47 | 16,512 | 10.59 | 28.25 | 47.52 |
| smol | 8.95 | 17,296 | 4.91 | 17,825 | 8.26 | 24.00 | 33.45 |
| Tokio | 6.51 | 16,512 | 4.28 | 16,512 | 9.79 | 26.97 | 61.04 |
| async-task | 14.43 | 16,512 | 6.80 | 16,512 | 5.96 | 20.58 | 30.39 |

The owner retains up to 256 empty signal and join pairs. The local hot path
can reuse both after a successful join with unique ownership. This workload
has 128 same-type tasks per batch and no retained wakers. After warmup there
is one box per future and one vector per batch. Cold starts, detached tasks,
stale wakers, oversized outputs and different result types may allocate more.
The timings include a completed-join fast path and are not a controlled
isolation of cache cost. The yield tail still exceeds smol in this run.

Remote submissions now enter the local executor in the worker's existing
allocation without an extra local join. The [worker run](../perf/admit.csv)
includes a median per-round remote p99 of 26.71 microseconds. In the
[placement probe](../perf/steal.csv), 256 CPU jobs prefer one of two workers.
Median batch time was 5.00 ms fixed and 2.20 ms with stealing enabled.
This synthetic skew deliberately favors redistribution. See the
[scheduling policy](runtime.md) for bounds and submission costs.

## Dispatch and storage probes

The worker notification change has its own [paired benchmark](fanout.md).
For local dispatch the owner now removes one task while holding the queue
lock used to check readiness. A ready root takes priority without removing
anything. A pending root allows a task tick even when it woke itself.
This avoids losing an entry on early root return, unwind or nested tick.
The selected task's Arc moves into the Waker. The [turn check](../crates/ritsu/proofs/turn.rs)
verifies the Rust decision and abstract FIFO remainder, assuming an exclusive
queue snapshot and correct deque operations.

The [before](../perf/dispatch-before.csv) and [after](../perf/dispatch-after.csv)
binaries used the same join changes and benchmark harness. On CPU 0 the
execution order was A B B A B A A B, with A using the previous two-lock
path. Each run used the method above. Across 40 measured samples per
workload and version, ready throughput went from 7.71 to 7.78 M/s and
yield throughput from 4.37 to 4.52 M/s. Yield p99.9 medians were 35.02 and
34.01 microseconds. A shorter exploratory run had worse tails with the
new path. Differences of this size may reflect host load.

Run the [storage probe](../perf/src/bin/storage.rs) with
`taskset -c 0 cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin storage`.
Each row measures 64 batches of 128 tasks following one warmup batch.
The [raw samples](../perf/storage.csv) include vector allocations and the
cost of a new executor per batch in fresh mode. Mixed alternates two
result types between batches. Large returns 512 bytes. Retained returns a
cloned waker that is consumed after joining, preventing reuse.

| Mode | Allocations per 8,192 tasks |
| --- | ---: |
| Warm | 8,256 |
| Fresh | 25,024 |
| Mixed | 16,448 |
| Large | 24,640 |
| Retained | 24,640 |

These cases measure the limits of reuse. A universal single-allocation
representation remains open.
