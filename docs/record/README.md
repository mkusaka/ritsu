# Project record

These pages say what was tried, measured or proved at the time. For current
behavior, use the [specifications](../README.md).

- [Progress, in full](../progress.md). Every entry is historical. The log
  keeps its original path so dated citations and links within it still work.
- [Task core experiments](../task-core.md) — [queue model](../task-core-queues.md), [p99 measurements](../task-core-tail.md), [per-worker queues](../task-core-shards.md)
- [Worker placement, shutdown and blocking work](runtime.md)
- [Driver and backend comparisons](defaults.md)
- [Worker readiness, migration and timer experiments](driver.md)
- [Admission and JoinSet proof development](storage.md)
- [Concurrency checker design and faults found](checking.md)
- [Soak protocols and results](soak.md)
- [Native waiters, permits and channels](primitives.md)
- [Retry reservations and conditional service](fair-queue.md)
- [I/O drivers, transfers and cancellation](io.md)
- [Waiting spawn verification](vacancy-proof.md)
- [Decisions](../decisions.md)

## Earlier sources cited by the progress log

Four citations refer to material no longer in the current tree. These links
open the revisions cited below:

- [SC lifetime witness](https://github.com/mkusaka/ritsu/blob/2aa0a1c3d025194f7e2f9ccd527755291a79257124ee01b158900e63e5d9df16/crates/verus-memory/proofs/index_lifetime.rs)
- [SC progress proof](https://github.com/mkusaka/ritsu/blob/2aa0a1c3d025194f7e2f9ccd527755291a79257124ee01b158900e63e5d9df16/crates/verus-memory/proofs/index_progress.rs)
- [Atomic slots](https://github.com/mkusaka/ritsu/blob/2aa0a1c3d025194f7e2f9ccd527755291a79257124ee01b158900e63e5d9df16/docs/atomic-slot.md)
- [Jump and overflow measurement](https://github.com/mkusaka/ritsu/blob/2ee2e8b072c226d3f795db7c83ce0eb56cc0a764e6c1f901e690402aded13b3f/docs/time.md#jump-and-overflow-measurement)

To read them locally, run:

```sh
git show 2aa0a1c3:crates/verus-memory/proofs/index_lifetime.rs
git show 2aa0a1c3:crates/verus-memory/proofs/index_progress.rs
git show 2aa0a1c3:docs/atomic-slot.md
git show 2ee2e8b0:docs/time.md
```

The timer comparison is under “Jump and overflow measurement” in that last
revision. The atomic slot scheduler described in the log is not a current
backend.
