# Bounded ticket inbox

On targets with native 64-bit atomics, `verus_memory::tickets::channel()`
creates cloneable producers and one exclusive receiver. The capacity is
seven byte tickets. All 256 values and repeated values are legal.

- `try_send` returns the uncommitted ticket on Full or Closed.
- `close` stops admission once. Dropping the last sender alone leaves the
  queue open. Call close explicitly when the consumer needs a terminal signal.
- `try_recv` drains accepted tickets in FIFO order, returning Empty while
  open or Closed when sealed and drained. Receiver drop seals and abandons
  outstanding entries.

## Linearization and progress

One AtomicU64 contains the complete FIFO in little-endian byte order.
Bytes 0 through 6 hold tickets and byte 7 contains the length plus 8 when
sealed. Every successful mutation linearizes at its AcqRel strong CAS.
A read-only result linearizes at the Acquire load or failed CAS that
supplied its snapshot. There are no stores outside those mutations.

A producer suspended before its CAS has reserved nothing. Each failed
strong CAS witnesses a change by another operation. With lock-free atomic
operations the queue operations are lock-free. An individual caller may
starve. Allocation, handle destruction, waking and payload storage are
outside this argument. Returning to the same word is safe because the
step depends only on current bytes and a caller-owned input. External
object identifiers still need separate lifetime and generation validation.

## Evidence and boundary

Verus checks the shared Rust append, remove and seal bodies. The history
invariant says that accepted entries equal delivered entries followed by
the remaining FIFO. The proof concerns an active receiver through drain.
It assumes linearizable atomics, standard byte conversions and correct
wrapper dispatch. Progress is argued above. The CAS loop and weak-memory
semantics are outside the deductive proof.

Loom runs the production loop with instrumented atomics. It explores
two sends racing closure, a stalled producer across full reuse and
publication of an independent relaxed payload. A negative control removes
acquire ordering and must expose a stale read. Native tests compare with
a bounded VecDeque, exercise saturation and stress producer ordering.

```sh
verus --crate-type lib crates/verus-memory/proofs/tickets.rs
cargo nextest run --locked -p verus-memory
bash scripts/memory.sh
cargo build --release --locked -p ritsu --example inbox
taskset -c 0-8 target/release/examples/inbox
```

## LocalExecutor inbox probe

Each producer sends 4,096 tickets, yields on full and wakes the root on
each acceptance. The root checks per-producer sequence modulo 32 and final
counts. Timings include thread creation, wakeups, executor polling, checks
and joins. Both queues have seven entries. The mutex uses a preallocated
VecDeque. One warmup pair per producer count is omitted. Subsequent pairs
alternate which queue runs first.

Median elapsed milliseconds on a shared AMD EPYC 9V74, CPUs 0–8, Rust
1.101.0 release build, seven pairs per row.

| Producers | Tickets | Mutex | Packed CAS |
| ---: | ---: | ---: | ---: |
| 1 | 4,096 | 1.133 | 0.954 |
| 2 | 8,192 | 2.420 | 1.742 |
| 4 | 16,384 | 7.468 | 4.814 |
| 8 | 32,768 | 20.708 | 8.299 |

These results cover byte tickets with a stable root waker only. The
scheduler keeps its existing queue. Replacing it would require safe task
ownership, overflow handling, cancellation and a representative workload
including tail latency. The [generic mailbox](mailbox.md) has additional
synchronization and was excluded from this comparison.

```csv
producers,round,tickets,mutex_ns,cas_ns
1,1,4096,1061659,734095
1,2,4096,1044793,1021859
1,3,4096,1132736,959886
1,4,4096,987588,798833
1,5,4096,1350445,954198
1,6,4096,1252907,787967
1,7,4096,1166778,970812
2,1,8192,2034245,1270975
2,2,8192,1918581,1741955
2,3,8192,2894300,1727583
2,4,8192,2291251,1766121
2,5,8192,2430100,1736186
2,6,8192,2420076,2423420
2,7,8192,2512846,1950077
4,1,16384,7202450,3793114
4,2,16384,6948277,4813722
4,3,16384,7468352,6562036
4,4,16384,11468597,4239827
4,5,16384,7886391,5666737
4,6,16384,7086395,3295204
4,7,16384,9140480,5015346
8,1,32768,31821049,7053396
8,2,32768,33719860,13359476
8,3,32768,28608519,7957048
8,4,32768,13548240,7106516
8,5,32768,20708137,10165684
8,6,32768,15001310,10560329
8,7,32768,17360304,8299113
```
