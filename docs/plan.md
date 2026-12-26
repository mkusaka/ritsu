# Implementation plan

## Parallel delivery

One integrator owns main, the lockfile, CI and the progress log. Work on independent paths in parallel from the same head. Agree on event types before splitting work. Re-read main before integrating and stop on unexpected edits. Commit small coherent changes directly to main after checking each batch. Record actual evidence and remaining assumptions in [progress](progress.md). Keep all repository text in English.

| Lane | Owned paths | First deliverable | Next dependency |
| --- | --- | --- | --- |
| Lifecycle | crates/verus-async | Total transition function shared with a Verus model | Map executable transitions and queue effects to linear rights |
| Memory | crates/verus-memory | One-shot publication and conservation proof | Pin iRC11 and demonstrate release/acquire transfer |
| Runtime | crates/ritsu | Local FIFO, cross-thread wakes, cancellation and join | Apply the two contracts to concrete task storage |
| Integration | scripts, CI, docs, workspace | Stable validation, Ohm fast path, smoke test | Maintain comparative measurements and proof ledger |

## Exit criteria

1. **Local baseline.** Run a non-Send future, wake during poll, wake from another thread, cancel pending and queued tasks, handle stale wakes, propagate panic and test shutdown. Verify lifecycle and publication models, report precisely which parts are connected to executable code. Exercise both crates together.
2. **Protocol refinement.** Prove that each runnable or enqueue in flight has a single owner. Compose task, join and queue operations. Compare a deliberately broken wake rule against the correct proof. Run an iRC11 message-passing experiment separately, including a relaxed negative control. Pin the backend only after checking its trust assumptions. Use verus-tla to prove conditional FIFO progress and document the remaining execution-to-trace gap.
3. **Parallel execution.** Start with a fixed owner per shard, bounded inboxes and lossless notification under saturation. Test park/wake races, shutdown and owner-thread destruction. Use Loom for bounded exploration and Miri for unsafe paths. Add stealing only for movable tasks when skew measurements justify it.
4. **I/O and scopes.** Add a deterministic clock and simulated completions before a Linux driver. Exercise cancellation before submission, racing completion and stale completion IDs. Check buffer reclamation and child cleanup. Extend to other OS backends independently.
5. **Performance.** Compare against async-task, smol and Tokio with matching semantics on the same pinned machine. Record compiler, CPU, concurrency, warmup, raw samples, allocation counts, throughput and p50/p99/p99.9 wake latency. Measure load imbalance and cancellation storms. Use official release builds. Require correctness checks after each optimization.

Only extract abstractions reused by distinct clients. Do not claim end-to-end verification, starvation freedom or performance wins based on a model or smoke benchmark alone.

## First implementation pass

| Phase | Delivered evidence | Remaining boundary |
| --- | --- | --- |
| 1 | Local executor, joins and cross-thread tests | External futures must cooperate |
| 2 | [Rights, transition refinement and FIFO](temporal.md), [Loom and iRC11](memory.md) | Runtime-to-trace refinement |
| 3 | [Fixed placement and optional stealing](runtime.md), [park races](../crates/ritsu/loom/README.md) | No unsafe paths in project code. No stealing of owner-bound work |
| 4 | [Readiness I/O and simulator](io.md), [completion model](completion.md), owned groups | OS and actual driver behavior remain trusted |
| 5 | [Comparison samples](performance.md), [worker stress](stress.md) | Repeat on isolated hardware |

See [follow-ups](follow-ups.md) for outstanding engineering and proof work.

## Extended checks

The [join and owner cleanup proof](join.md) now covers the exclusive join
operations. The [conditional progress theorem](temporal.md) extends from a
surviving wake obligation through FIFO service. [Targeted notification](fanout.md)
and [Linux file completions](uring.md) have dedicated checks. See the
[engineering log](progress.md) for evidence and open trust boundaries.
