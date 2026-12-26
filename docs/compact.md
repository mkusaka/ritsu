# Compact local tasks

Enable `compact` and construct `ritsu::compact::Executor::with_capacity(n)`.
This is an explicit experiment. The default LocalExecutor, its proof path
and the multi-worker scheduler are unchanged. Capacity reserves the run
queue, registry and free list. Growth beyond it is permitted.

The safe async-task 4.8 adapter places a small future, result storage,
scheduler capture and header in a shared allocation. The owner keeps a
waker until the future is dropped. A lease releases its slot even before
the first poll. Abort checks waker identity so an old handle cannot cancel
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
| Compact reserved for one | 5 | 1 | 0 | 0 | 0 | 6 | 416 |
| Compact without reservation | 2 | 3 | 1 | 0 | 0 | 6 | 416 |

The reserved spawn alone allocates 104 bytes here. This does not bound
large futures, user allocations, queue growth, retained wakers or process
startup. The optional dependency's allocation, pinning, reference counts,
raw waker and destruction are trusted. The adapter has no Verus refinement.
Keep this opt-in until adversarial retention and throughput are measured
and the storage contract is verified. Disable the feature to roll back.

## Burst and retention checks

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin burst`.
The [raw burst samples](../perf/burst.csv) use the same machine and compiler
as above. Each fresh executor accepts 128 handles before the first tick.
The harness vector is preallocated outside the region. Live bytes are
sampled after construction, submission, polling, joining and shutdown.
Timing starts before construction and ends after the first tick. Discard
sample zero for timing, then take the median and range of eleven samples.

| Case | Spawn allocations | Total allocations | Reallocations | Sampled peak bytes | First tick done, ns |
| --- | ---: | ---: | ---: | ---: | ---: |
| Reference | 386 | 390 | 20 | 21,624 | 8,402 (8,072–11,026) |
| Compact reserved | 128 | 133 | 0 | 22,680 | 14,382 (14,161–15,052) |
| Compact unreserved | 130 | 133 | 15 | 22,680 | 15,213 (14,602–15,704) |

Reserved compact saves allocation calls but takes longer to reach the
first poll and has a higher sampled peak here. This is a fixed-order
instrumented microbenchmark on a shared host. Keep the default unchanged.
CI checks counts only. The compact integration suite additionally exercises
a pinned local future across registry growth, an 8 KiB output, and last
waker release from another thread after shutdown. This is test evidence
for address stability and cleanup, not an allocation bound for that case.
