# Compact local tasks

Enable `compact` and construct `ritsu::compact::Executor::with_capacity(n)`.
This is an explicit experiment. LocalExecutor remains the default. Capacity reserves the run
queue and registry. Vacant slots form an in-place free list. Growth beyond it is permitted.

The safe async-task 4.8 adapter places a small future, result storage,
scheduler capture and header in a shared allocation. New tasks enter the FIFO without notifying
the owner, which is already running. Remote publication still notifies it.
The first tick installs a retained waker before entering user code.
The root gets its first poll directly without a synthetic wake. A lease releases its slot even before
the first poll. Abort checks a monotonically increasing generation so an old handle cannot cancel
a replacement. Drop of an attached handle requests cancellation. Detach
leaves cleanup with the executor. Remote wakers publish runnable objects
under a mutex. Shutdown waits for any in-flight publisher, drops queued
tasks on the owner and releases the queue storage. This requires eventual
publication. Poll panics can unwind through tick. Destructors must not panic.

## Fresh executor measurements

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin cold`.
[Ten samples](../perf/cold.csv) on Linux x86_64 AMD EPYC 9V74, rustc 1.101.0,
System allocator via stats_alloc. No warmup. Every sample used a fresh
executor within one process and the same immediate usize result. All ten
gave the same counts. The probe excludes output formatting and records frees.

| Configuration | Setup | Spawn | Poll | Join | Close | Total allocations | Bytes allocated |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Default reference | 2 | 5 | 1 | 1 | 0 | 9 | 480 |
| Compact reserved for one | 4 | 1 | 0 | 0 | 0 | 5 | 296 |
| Compact without reservation | 2 | 3 | 0 | 0 | 0 | 5 | 416 |

The reserved spawn alone allocates 104 bytes here. This does not bound
large futures, user allocations, queue growth, retained wakers or process
startup. The optional dependency's allocation, pinning, reference counts,
raw waker and destruction are trusted. The [generation proof](../crates/ritsu/proofs/compact.rs)
checks the exact generation and abort predicates. An older handle cannot
cancel a reused slot given the registry high-water invariant. Exhaustion
panics before reuse. The registry invariant, free list and task storage
are outside this proof.
Keep this opt-in until adversarial retention and throughput are measured
and the storage contract is verified. Disable the feature to roll back.

## Burst and retention checks

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin burst`.
The [burst samples](../perf/burst.csv) use 128 tasks and one fresh executor
per sample. The handles vector is preallocated outside the measured region.
Time begins before construction. The first timestamp includes all spawns
and the first tick. The second includes all 128 ticks and joins. Live bytes
are sampled after setup, submission, polling, joining and shutdown.

For [paired runs](../perf/compact-ab.csv), build the same benchmark twice
with separate target directories. In the baseline copy use compact.rs
from d9c4c9e, keeping the rest of the sources identical. Alternate baseline
and candidate process order for six rounds. Skip sample zero per process.
The table reports medians of the remaining 66 samples per row in nanoseconds.

| Case | Through first tick | Through all joins | Total allocations | Reallocations | Sampled peak bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Reference in candidate build | 8,533 | 18,803.5 | 390 | 20 | 21,624 |
| Prior compact reserved | 14,777.5 | 33,080 | 133 | 0 | 22,680 |
| New compact reserved | 4,872 | 11,722.5 | 132 | 0 | 22,680 |
| New compact unreserved | 5,828.5 | 12,744 | 132 | 10 | 22,680 |

Reserved spawn uses 128 allocations for 128 tasks. The improvement extends
through join. The peak still exceeds the reference. These immediate futures
on a shared host do not predict I/O latency or throughput under contention.
CI asserts counts, never timings. Tests exercise pinning across registry
growth, 8 KiB results, stale handles, remote last wake, abort before and
during first poll, and shutdown races.
